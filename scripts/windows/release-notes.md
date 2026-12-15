**Windows tray app · x64 · Manager 0.3.0**

Download `RemoteCodex.DeviceManager.exe` and run it to install or replace the Manager. Existing registrations and workspaces stay in place. This self-contained EXE is unsigned. Verify it using the accompanying SHA-256 file.

- **Overview** shows connection status, the computer, Relay, workspace and installed versions. Connect or disconnect from any page.
- **Connection** opens on first use. Choose **Manage devices**, copy the Windows setup command, paste it and check the workspace before connecting. The Manager reads the command locally without executing PowerShell.
- **Updates** keeps Supervisor maintenance separate from Manager downloads. The [Manager release list](https://github.com/dufangshi/pockymoe/releases?q=windows-device-manager-v0.) filters out runtime releases.
- Setup and migration now select a verified Windows build when the latest runtime only ships other platforms.

This release contains only the Windows Manager. The [latest Supervisor release](https://github.com/dufangshi/pockymoe/releases/latest) keeps its own version and update channel.
