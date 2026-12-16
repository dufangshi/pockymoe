**Windows Device Manager 0.4.1 · x64**

Download and double-click `RemoteCodex.DeviceManager.exe`. The single-file Manager includes the latest Windows Supervisor and matching Web files available when it was built. This EXE is unsigned. Verify the accompanying SHA-256 file.

- **New device** — First launch installs the verified Supervisor locally. Open **My devices**, copy the Windows setup command, paste it and connect.
- **Existing device** — Keep the saved registration. Once active tasks finish, choose **Update to** on the Supervisor row. Older versions including 0.13.45 can now upgrade when the latest runtime release skips Windows. Upgrading requires GitHub access.
- **Update progress** — Follow each stage through restart and reconnection. The Manager checks the new process and running version before confirming success.
- **Update details** — See why a newer release skips Windows, the last maintenance result and the available worker log. Review the redacted details before sharing them.
- **Smaller download** — Single-file compression keeps .NET, Supervisor and the matching Web files in one EXE.

[Manager releases](https://github.com/dufangshi/pockymoe/releases?q=windows-device-manager-v0.) and [Supervisor releases](https://github.com/dufangshi/pockymoe/releases/latest) have independent versions and update channels.
