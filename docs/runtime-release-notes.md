Releases can skip the Windows build.

**Changed**

- A release may now come without a Windows build; its notes say so. Windows devices then stay on the newest version that has one: Check for updates offers it when it is newer, otherwise reports the device as up to date and names the latest version, which has no Windows build. The Windows setup command installs that version too.

**Known limits**

- A device on 0.14.27 or older cannot update to a later release that has no Windows build, so update every device to this version, which has one. Linux and macOS devices that miss it can run their setup command again.
- While the latest release has no Windows build, the Windows Device Manager cannot connect a new device; use the Windows setup command from the Devices page instead.

Update a device from Settings → Check/Update.
