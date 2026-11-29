# VS Code

Pockymoe offers VS Code two ways. The **thread dock** embeds the open-source openvscode-server next to a thread (owner only, Linux devices). **Official VS Code** opens a thread's folder in vscode.dev through Microsoft's Remote Tunnels, with the Marketplace and your extensions (owner only, new tab). The official server's licence does not allow embedding it or serving it to others, which is why the dock uses openvscode-server.

Pockymoe has two ways to use VS Code with a thread (issue #179). This page
keeps one section for each.

## VS Code in the thread dock (openvscode-server)

The built-in plugin `pockymoe.vscode` shows [openvscode-server](https://github.com/gitpod-io/openvscode-server)
(MIT; extensions come from [Open VSX](https://open-vsx.org)) in a thread's
right dock, opened at the thread's working directory or worktree. It is a
[web panel](builtin-plugins.md#web-panels). It does not replace the file
browser, which stays the tool on phones.

### Turning it on

Settings → Plugins → VS Code. The plugin is off on every device until its owner
enables it. Enabling it downloads openvscode-server 1.109.5 for the device and
checks the archive against a SHA-256 pinned in the source
(`crates/runtime/src/plugins/vscode.rs`); an archive that does not match is
deleted and nothing is installed. The server is unpacked into
`<database>.plugin-data/pockymoe.vscode/` (mode 0700), next to its user data
and extensions. `POCKYMOE_OPENVSCODE_SERVER_URL` replaces the download address
(a mirror, or a test server); the pinned checksum still applies.

The plugin's settings show its state: **Not installed**, **Installing…**,
**Installed, not running**, **Running** or **Failed** (the reason is behind the
mark, with a retry). **Install** retries a failed download; **Remove** stops the
server and deletes it with its settings and extensions, after a confirmation.
**Stop after idle** is the idle period (default 15 minutes, 1–1440).

The CLI equivalents are `pockymoe plugin enable pockymoe.vscode` and
`pockymoe plugin run pockymoe.vscode status|install|remove`.

openvscode-server publishes Linux builds only. The plugin is available on
Linux x64 and arm64 (WSL included) and unavailable, with that reason, on macOS
and Windows.

### Running

One server per device. Opening the panel in any thread starts it if it is not
running and opens that thread's folder (`/?folder=<working directory>`); the
same server serves every thread. It runs as the Supervisor's OS user, without
the Supervisor's own credentials in its environment, bound to `127.0.0.1` on a
free port, with telemetry off (`--telemetry-level off`). The device stops it
when no panel has been open for the idle period: an open editor keeps a
WebSocket, so a panel that is open counts as use. Starting the server first stops one
that a previous Supervisor process left running.

Each open VS Code window uses about 0.5–1 GB of memory on the device.

### Connection token

The server requires a connection token (`--connection-token-file`, a new
random token on every start, in a 0600 file next to the server). Without one,
any local process or user on the device could reach the editor, and its
terminal, on the loopback port.

Pockymoe never puts the token in an address: not in the launch address, the
frame's address or any request to the Web. The page opens at the plain folder
path; the device's preview bridge adds the token as the `vscode-tkn` cookie to
every request it forwards to the server, and sets that cookie in a browser that
does not send it yet (`crates/supervisor/src/preview_cookie.rs`). The browser
has to hold it: openvscode-server has no token mode other than "required" or
"none", and the editor's own scripts read the cookie, send the token in their
WebSocket handshake message (which the device cannot add) and append it as
`tkn=` to their resource requests. Those requests only go to the panel's
preview origin, behind the Relay's sign-in. The cookie and the token belong to
that origin and the owner's browser; a server restart replaces the token. The
Relay already sees all preview traffic and can open connections to the mapping
under its lease ([port previews](port-previews.md#bound-devices)), so it learns
nothing it could not reach otherwise.

### Who gets the panel

Only the device's owner, on a desktop width:

- VS Code has a terminal. A share or grant never reaches a terminal in
  Pockymoe, read or control (`pockymoe_protocol::access::terminal_route`), so a
  thread's recipients do not get the panel, including those with control. The
  open route (`POST /api/threads/{thread}/plugins/{plugin}/panels/{panel}/open`)
  is owner-only on the Relay and on the device.
- The panel's preview mapping records no thread: it opens for the owner only,
  as the DSH console's does ([who can open a mapping](port-previews.md#who-can-open-a-mapping)).
  It is embeddable (`embed`) and is removed when the server stops.
- It follows the plugin's switch: the device's, and the thread's own override.
- Threads that run in an isolated environment do not get it: the server runs on
  the device, not inside the environment where the thread's files and processes
  are. The panel says so instead of opening.
- It needs the Relay's preview gateway; the Supervisor's own local Web does not
  offer it.

### Tests

`plugins::vscode` (runtime) covers the pinned releases, the checksum refusal and
install, the command line and the folder path; `web_panels` and
`preview_cookie` (Supervisor) cover starting on open, the idle stop, the
plugin switch, the token cookie and WebSocket upgrades; `access` covers the
owner-only routes. `e2e/vscode-panel.spec.ts` (with
`-c playwright.account-key.config.ts` and `E2E_OPENVSCODE_ARCHIVE` set to the
pinned archive) enables the plugin, lets it install from a local copy of the
archive, opens the panel in a thread on a protected device, edits and saves a
file there, and checks that no address the Web opens carries the token. With
`E2E_VSCODE_SCREENSHOTS=1` it also saves the dock and the plugin settings in
every theme, light and dark, and the phone's thread page without the panel.

## Official VS Code through Remote Tunnels

A device's owner can open a thread's checkout or a workspace in the official
VS Code on [vscode.dev](https://vscode.dev), through Microsoft's
[Remote Tunnels](https://code.visualstudio.com/docs/remote/tunnels). The device
runs Microsoft's VS Code CLI as `code tunnel`; the browser opens
`https://vscode.dev/tunnel/<name>/<folder>` in a new tab. Nothing is embedded in
Pockymoe and nothing goes through the Pockymoe relay or its preview gateway.

### Security and privacy

- **Microsoft carries the traffic.** The tunnel connects out to Microsoft's
  dev-tunnels service in Azure (`global.rel.tunnels.api.visualstudio.com`), and
  vscode.dev reaches the device through it. Microsoft documents the connection as
  end-to-end encrypted over SSH; Pockymoe adds nothing to it and cannot see it.
- **The account is the owner's.** The tunnel signs in to a GitHub or Microsoft
  account. Anyone signed in to vscode.dev with that account can open the
  tunnel, and gets **full access to the device as the user the Supervisor runs
  as**: files, terminals and extensions, not limited to a workspace or to
  Pockymoe's agent isolation.
- **Share recipients get nothing from it.** The tunnel's routes
  (`/api/management/vscode-tunnel`) and its sign-in terminal
  (`/api/shells/sign-in`) are owner-only: no share or grant reaches them, nor a
  scoped agent interface (Treer). The Web shows **Open in VS Code** to the
  device's owner only; a recipient's browser never asks for the tunnel's state.
- Microsoft limits an account to 10 registered tunnels and may delete an unused
  one when an 11th is created.

Settings states the first three points in a note that theme packs may restyle
but not hide.

### Settings → VS Code

The device's **VS Code** settings tab (on the device's page in Relay mode, in the
settings window in local mode; not in a Treer Agent UI) shows the tunnel's state
in words: Not installed, Not signed in, Stopped, Starting…, Running as
`<name>`, or Stopped after an error (the CLI's last output behind an error mark,
with Retry).

1. **Install.** The CLI may not be bundled with Pockymoe, so the device downloads
   it from Microsoft. Settings links the
   [Visual Studio Code Server License Terms](https://aka.ms/vscode-server-license)
   and the [Microsoft Privacy Statement](https://privacy.microsoft.com/en-US/privacystatement);
   **Install** stays disabled until the owner ticks the acceptance box. The device
   records when (`licenseAcceptedAt`) and refuses an install without it. It asks
   Microsoft's update service for the latest stable build of its platform
   (`https://update.code.visualstudio.com/api/update/<build>/stable/latest`,
   builds `cli-alpine-x64`, `cli-alpine-arm64`, `cli-linux-armhf`,
   `cli-darwin-x64`, `cli-darwin-arm64`, `cli-win32-x64`, `cli-win32-arm64`;
   Linux uses the static Alpine builds Microsoft links for Linux), accepts only an
   HTTPS download from a Microsoft host, and checks the archive against the
   SHA-256 the service publishes. It extracts only the `code` executable,
   checks that it reports the published version, and shows the version and the
   SHA-256. **Update** repeats this for Microsoft's current build; a running
   tunnel stops for the swap and starts again. **Remove…** stops the tunnel,
   unregisters it from the account (best effort) and deletes the CLI, its
   sign-in and the recorded acceptance.
2. **Sign in.** **Sign in with GitHub** or **Sign in with Microsoft** opens the
   harness sign-in window ([device setup](device-setup.md#signing-in-to-a-harness))
   running `code tunnel user login --provider <github|microsoft>` with the
   tunnel's CLI data directory. Both are device-code logins: open the link the
   terminal prints from any browser and enter the code. When the command ends the
   device checks `code tunnel user show` and records the result as the
   `vscode-tunnel` `signIn` job. Windows devices have no Web terminal; Settings
   says to run the command on the device instead.
3. **Start / Stop.** **Start** runs
   `code tunnel --accept-server-license-terms --name <name> --cli-data-dir <dir>`
   as a child of the Supervisor in its own process group, after `code tunnel kill`
   for the same data directory ends a tunnel an earlier Supervisor process left
   behind. The state turns Running when the CLI prints its vscode.dev link, and
   Settings links **Open vscode.dev**. A tunnel that asks for a device-code login
   (its account was signed out or revoked) is stopped and shows Not signed in; one
   that does not connect within two minutes, or exits on its own, shows the error.
   One that exits after running for a minute or more is started again after ten
   seconds, up to five times in a row. **Stop** ends the process group and turns
   the tunnel off; **Sign out** stops it and runs `code tunnel user logout`.
   A started tunnel starts again with the Supervisor until the owner stops it.

`tunnel service install` is not used: it would leave an operating-system service
that Pockymoe does not see, update or stop.

#### The tunnel name

The machine name is the device's host name, lowercased to letters, digits and
`-` and cut to 13 characters, then `-` and six hex digits of a hash of the host
name and the data directory (`studio-mac-1a2b3c`): at most the CLI's 20
characters, the same across restarts and reinstalls, and different for two
Supervisors on one host. It is stored on the first start.

### Open in VS Code

While the tunnel runs, the owner sees **Open in VS Code**:

- in a thread's tools menu, after Download transcript, opening the thread's
  worktree when it has one, otherwise its workspace folder;
- in a workspace's menu (`workspaceActions`), after New thread.

The address is `https://vscode.dev/tunnel/<name>/<absolute folder>` with each
path segment encoded; a Windows path keeps its drive (`/C:/Users/…`). It opens in
a new tab without an opener. The entry is absent, not disabled, while the tunnel
is not running and for anyone but the owner (see
[UI principles](ui-principles.md) §3). The Web reads the state once per device
and keeps it for 30 seconds; Settings forgets it after a change. An isolated
environment's thread opens the device's copy of the same folder, outside the
container.

### Files and API

Everything lives in `vscode-tunnel/` beside the Supervisor's database
(`~/.remote-codex/` for an installed Supervisor):

| Path | Contents |
| --- | --- |
| `bin/code` (`code.exe`) | The CLI |
| `cli-data/` | The CLI's data directory: its sign-in token, the VS Code Server it downloads when a client connects, its logs |
| `state.json` | `licenseAcceptedAt`, `licenseTerms`, `installed` (`version`, `sha256`, `platform`, `sourceUrl`, `installedAt`), `enabled`, `name` |

A tunnel the owner runs by hand with the CLI's default data directory is
unaffected.

- `GET /api/management/vscode-tunnel`: `supported`, `platform`, `licenseUrl`,
  `privacyUrl`, `licenseAcceptedAt`, `installed`, `enabled`, `state`
  (`notInstalled`, `signedOut`, `stopped`, `starting`, `running`, `error`),
  `signedIn`, `account` (`github`, `microsoft` or null), `name`, `url`, `error`,
  `log` (the last 30 lines of output), `signInAvailable`, `cliDataDir`, `job`.
- `POST /api/management/vscode-tunnel` with `{action}`: `install`
  (`acceptLicense: true` the first time; answers 202 and runs as the
  `vscode-tunnel` job in `/api/management/jobs`), `start`, `stop`, `signOut`,
  `uninstall`.
- `POST /api/shells/sign-in` with `{agentId: "vscode-tunnel", provider}`.

Code: `crates/runtime/src/vscode_tunnel.rs`, `crates/supervisor/src/vscode_tunnel.rs`,
`crates/supervisor/src/sign_in_shell.rs`, `apps/supervisor-web/src/lib/vscodeTunnel.ts`,
`components/VsCodeTunnelSettings.tsx`, `components/VsCodeOpenLink.tsx`.

### Testing

Unit tests drive the install, sign-in and run states with a stand-in CLI.
`vscode_tunnel::tests::real_cli_installs_and_asks_for_a_sign_in` (ignored by
default; it needs the network) installs Microsoft's real CLI, checks its
SHA-256 against Microsoft's, and starts `code tunnel` until it asks for a
device-code login, with no account:

    cargo test -p pockymoe-runtime --lib vscode_tunnel::tests::real_cli -- --ignored

A completed sign-in, a running tunnel and opening vscode.dev need a real GitHub
or Microsoft account and are not covered by automated tests.
