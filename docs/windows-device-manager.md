# Windows Device Manager

The independently versioned Windows x64 tray app lives in
`apps/windows-device-manager`. Download its self-contained EXE and checksum from
the `windows-device-manager-vVERSION` GitHub release. Manager releases use
`--latest=false` so `/releases/latest` remains the runtime release. The
[Manager release list](https://github.com/dufangshi/pockymoe/releases?q=windows-device-manager-v0.)
filters the repository's releases to the Windows tray app.

## Install and connect

Double-click the EXE to open the window immediately, including when the Manager
is already in the tray. **Connection** opens on first use. Choose **My devices**,
copy a Windows setup command, paste it into the Manager, review the workspace
and Relay, then select **Connect**. The app parses the command without evaluating
pasted PowerShell. Both current account-bound commands (including enrollment
secrets and setup codes) and legacy environment assignments are accepted.
Secrets remain masked and are not written to Manager settings or logs.

Manager releases from 0.4.0 include the newest stable Windows x64 Supervisor
and matching Web files available at build time. On a fresh machine, first launch
verifies and installs them locally. Connecting still requires Relay access.
An existing installation keeps its current version until you choose to update.
GitHub latest can skip Windows ([Windows builds](github-runtime.md#windows-builds)).
For native versions 0.13.3 through 0.14.27, finish active work before updating.
The Manager authenticates the device, checks its process and installation, and
uses the bundled native maintenance command to select a Windows build. This avoids
the older updater's assumption that every release includes Windows. Checking and
upgrading need GitHub access. Setup refuses downgrades and
fails closed on ambiguous checksums or verification errors. It does not install Node,
the retired Pockymoe npm package, or a specific Agent. Install/configure Agents
in Web Settings. The window uses a single Classic light appearance.

Registered computers open on **Overview**. Disconnect before editing **Connection**.
The Supervisor row shows **Check for updates** or **Update to** with the available version. **Manager releases**
opens the dedicated download list. Run the downloaded EXE to replace the tray app.
Closing the window hides it to the tray. Windows sign-in startup is optional.
Disconnect or the tray's offline/exit action stops this device. Check/Update
requires a running native device and uses its authenticated loopback management
API. The native worker owns restart and verification. The Manager does
not roll back a migrated database. It waits during maintenance instead of
starting a competing Supervisor. Reconnect reads `native/current.json` each
time, so it follows updates started in Web Settings too. After a workspace
change, the Manager waits for a new Supervisor process and reports the
maintenance error if the restart fails or rolls back.

From Manager 0.4.1, **Check for updates** shows the newest Windows version and
the Supervisor's explanation when a newer GitHub release skips Windows. The
last update or restart can have failed even if the current version is online.
**Update details** shows the running and installed versions, maintenance phase,
error and a redacted excerpt from the job's own local `update.log` when available.
Review local file paths before sharing copied details. The progress bar follows
maintenance stages, not downloaded bytes. The Manager follows the native journal
beside the configured database while the local API restarts, ignores previous
jobs, and verifies the new PID, version and Relay connection after completion.
The compressed EXE still includes .NET and the verified offline installation.

## Existing installations

The executable/assembly name, mutex/pipe, current-user startup registry value,
`%LOCALAPPDATA%\RemoteCodex` and `~/.remote-codex` paths remain compatible.
A Manager upgrade does not delete device configuration, SQLite history, Agent
credentials or transport identity. Config readers prefer `POCKYMOE_` keys and
accept `REMOTE_CODEX_` keys.

Native devices installed with PowerShell can be discovered by the Manager.
Windows runtimes older than 0.13.3 require a one-time offline migration because
their PowerShell 5.1 launchers stop on ordinary stderr and cannot reliably stop a
headless Supervisor during maintenance. Disconnect, then Connect; the Manager
reuses the saved registration and installs the current native release. It never
automatically restarts an affected older binary or stops a running old device.
For a retired npm device, explicitly disconnect the old Supervisor before
migrating and paste its current Windows setup command. The old device token,
Relay, local port and absolute database path must match the saved registration;
native setup refuses to overwrite a different registration. Running legacy
installations are not silently stopped or reinstalled during Manager startup.

## Validation and release

Manager 0.2.1 starts its hidden Windows Supervisor launcher directly instead of
using WMI/CIM process creation, requesting breakaway from the caller's Windows
Job so maintenance is independent of the Manager's lifetime. During setup with existing runtime releases it
also watches for an unconsumed one-use launcher: after five seconds it checks
the activated version, executable, device configuration and log path before
starting that launcher directly. It ignores launchers from before the current
setup attempt and never repeats enrollment. Setup has a three-minute deadline
and reports when it is waiting for the Relay connection. These changes require
only a Manager update; the downloaded runtime remains the verified GitHub release.
Manager-initiated maintenance uses the same recovery while polling its job. It
validates the worker plan's device/status paths and checks the copied worker's
SHA-256 against the installed executable before starting it. The native worker
still owns draining, restart, verification and task recovery.
Recovery parses payloads with System.Text.Json and writes a UTF-8 launcher,
avoiding the legacy Windows PowerShell JSON parser during native restarts.

`dotnet build apps/windows-device-manager/RemoteCodex.DeviceManager.csproj`
can cross-compile on Linux. Windows validation is
`scripts/windows/build-device-manager.ps1 -SeedDirectory <directory>`. Supply the
verified release's `remote-codex-win32-x64-msvc-cli.exe`, `remote-codex-web.zip`,
`runtime-version.txt` and `SHA256SUMS` there. The build checks the self-contained EXE,
parser, checksums, release selection, authentication, state and English and Chinese
layouts at 100%, 150%, and 200% scale. `--native-self-test PATH_TO_VERIFIED_RUNTIME`
adds a real, isolated local Relay, account-bound native setup, authenticated
upgrade from 0.13.45, Check, maintenance restart, reconnect following current.json, and preservation
of legacy configuration and device identity. Tests require
`POCKYMOE_DEVICE_MANAGER_TEST_ROOT`; never point it at a real user profile.

The dedicated `windows-manager-release.yml` runs these gates and uploads the EXE,
checksum and screenshots. Its native lifecycle test uses the newest runtime release
that has a Windows build, which need not be GitHub latest. After reviewing artifacts, dispatch it on main with
`publish=true`. It creates an immutable Manager tag/release, without runtime or
npm publishing. The EXE is currently unsigned; users can verify its SHA-256.
