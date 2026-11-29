# VS Code through Remote Tunnels

A device's owner can open a thread's checkout or a workspace in the official
VS Code on [vscode.dev](https://vscode.dev), through Microsoft's
[Remote Tunnels](https://code.visualstudio.com/docs/remote/tunnels). The device
runs Microsoft's VS Code CLI as `code tunnel`; the browser opens
`https://vscode.dev/tunnel/<name>/<folder>` in a new tab. Nothing is embedded in
Pockymoe and nothing goes through the Pockymoe relay or its preview gateway.

## Security and privacy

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

## Settings → VS Code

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

### The tunnel name

The machine name is the device's host name, lowercased to letters, digits and
`-` and cut to 13 characters, then `-` and six hex digits of a hash of the host
name and the data directory (`studio-mac-1a2b3c`): at most the CLI's 20
characters, the same across restarts and reinstalls, and different for two
Supervisors on one host. It is stored on the first start.

## Open in VS Code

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

## Files and API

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

## Testing

Unit tests drive the install, sign-in and run states with a stand-in CLI.
`vscode_tunnel::tests::real_cli_installs_and_asks_for_a_sign_in` (ignored by
default; it needs the network) installs Microsoft's real CLI, checks its
SHA-256 against Microsoft's, and starts `code tunnel` until it asks for a
device-code login, with no account:

    cargo test -p pockymoe-runtime --lib vscode_tunnel::tests::real_cli -- --ignored

A completed sign-in, a running tunnel and opening vscode.dev need a real GitHub
or Microsoft account and are not covered by automated tests.
