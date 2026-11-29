Open a thread in official VS Code, previews that only Pockymoe can frame, and the groundwork for organisations and projects.

**New**

- **Official VS Code through Remote Tunnels.** A device's VS Code tab installs Microsoft's VS Code command-line tool (downloaded from Microsoft after you accept its licence, checked against Microsoft's checksum), signs it in with GitHub or Microsoft in a terminal in the browser, and keeps a tunnel running. Then "Open in VS Code" on a thread or workspace opens that folder in vscode.dev in a new tab, with the Marketplace and your extensions. Only the device owner sees it. Microsoft carries the tunnel's traffic, and the signed-in account gets full access to the device.
- **Embeddable previews.** `pockymoe preview create --embed` lets a preview appear inside the Pockymoe Web; the side-panel editor that uses it comes next.
- **Organisations and projects, groundwork.** Devices now verify signed organisation and project records themselves (rosters, attachments, memberships, revocations), and the Relay stores them. Nothing is visible yet; the pages come in a later release.

**Fixes**

- **Previews can no longer be framed by other sites.** A preview now allows framing only by the Pockymoe Web itself; before, another page on the same domain could frame it.

Update a device from Settings → Check/Update.
