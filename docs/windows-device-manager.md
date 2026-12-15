# Windows Device Manager

The independently versioned Windows x64 tray app lives in
`apps/windows-device-manager`. Download its self-contained EXE and checksum from
the `windows-device-manager-vVERSION` GitHub release. Manager releases use
`--latest=false` so `/releases/latest` remains the runtime release. The
[Manager release list](https://github.com/dufangshi/pockymoe/releases?q=windows-device-manager-v0.)
filters the repository's releases to the Windows tray app.

## Install and connect

Open the EXE. **Connection** opens on first use. Choose **Manage devices**,
copy a Windows setup command, paste it into the Manager, review the workspace
and Relay, then select **Connect**. The app parses the command without evaluating
pasted PowerShell. Both current account-bound commands (including enrollment
secrets and setup codes) and legacy environment assignments are accepted.
Secrets remain masked and are not written to Manager settings or logs.

The Manager downloads the latest versioned native Rust runtime from GitHub,
verifies its checksum and reported version, and calls native setup to install
the matching Web bundle and establish account trust. A runtime release may have no
Windows build ([Windows builds](github-runtime.md#windows-builds)). From Manager
0.3.0, setup and migration then look for the newest supported stable release with
the Windows x64 binary, Web bundle and checksums. Setup refuses downgrades and
fails closed on ambiguous checksums or verification errors. It does not install Node,
the retired Pockymoe npm package, or a specific Agent. Install/configure Agents
in Web Settings. Classic and Plum themes each have light/dark variants; the
selection is saved per Windows user.

Registered computers open on **Overview**. Disconnect before editing **Connection**.
In **Updates**, Check and Update apply to the Supervisor. **Manager releases**
opens the dedicated download list. Run the downloaded EXE to replace the tray app.
Closing the window hides it to the tray. Windows sign-in startup is optional.
Disconnect or the tray's offline/exit action stops this device. Check/Update
requires a running native device and uses its authenticated loopback management
API; the Supervisor drains/restarts and recovers tasks itself. The Manager does
not roll back a migrated database. It waits during maintenance instead of
starting a competing Supervisor. Reconnect reads `native/current.json` each
time, so it follows updates started in Web Settings too.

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
`scripts/windows/build-device-manager.ps1`: self-contained publish, isolated
parser/checksum/release selection/auth/state tests, plus screenshots of each page in four themes
at 100%, 150%, and 200% scale. `--native-self-test PATH_TO_VERIFIED_RUNTIME`
adds a real, isolated local Relay, account-bound native setup, authenticated
Check, maintenance restart, reconnect following current.json, and preservation
of legacy configuration and device identity. Tests require
`POCKYMOE_DEVICE_MANAGER_TEST_ROOT`; never point it at a real user profile.

The dedicated `windows-manager-release.yml` runs these gates and uploads the EXE,
checksum and screenshots. Its native lifecycle test uses the newest runtime release
that has a Windows build, which need not be GitHub latest. After reviewing artifacts, dispatch it on main with
`publish=true`. It creates an immutable Manager tag/release, without runtime or
npm publishing. The EXE is currently unsigned; users can verify its SHA-256.
