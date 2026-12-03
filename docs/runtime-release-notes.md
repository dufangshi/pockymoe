Default Relay home to Devices, remove duplicate Home icons, and surface Organizations; One inbox for invitations, and nothing shared or appointed without a yes; Devices join an organization directly, and the organization pages are redesigned; Persistent Dokploy sandboxes replace thread execution environments.

**New**

- **Inbox.** Invitations and approvals that wait for you now gather in one inbox: shares and access offered to you, safety-code checks for people you shared with, organization invitations and the members waiting for your approval, becoming an organization's first admin or an admin, sandbox assignments and project members waiting for your approval. Each item has its own **Accept** and **Decline**. During work it appears only as a small envelope with a count next to the notification bell; the Devices page and the account menu always open it, with a **History** tab.
- **Organization devices.** A device owner in an organization adds a device (or one workspace) to it with a signed ceiling: threads, files, new threads and, optionally, the terminal. Admins choose who sees it (everyone, some projects or some members), the default access and per-member exceptions, always within the owner's ceiling. The relay and the device both enforce it. The terminal opens only when both the owner and an admin allow it; shares and projects never open it.
- **Persistent sandboxes.** Settings → Persistent sandboxes creates a standalone Linux sandbox on your Dokploy without an org: a container with its own Pockymoe that keeps running when this device's Supervisor restarts or updates. Choose a size, the profile (**Standard development · sudo**, the default, or **Locked · read-only**), optional TUN for Tailscale or WireGuard, host directories inside the connection's allowed roots and this device's Codex, Claude, GitHub, Gemini, Antigravity or DeepSeek sign-ins. Paste a Devices → Add device command, from your account or a friend's, and the sandbox joins Relay as that account's device. Agents use `pockymoe sandbox`.
- Org sandboxes take the same Standard or Locked profile and TUN option; the admin's signed record carries them.

**Changed**

- Opening Pockymoe in Relay mode now lands directly on Devices instead of an extra landing page; signed-out visitors go straight to sign in.
- Removed the duplicate Home icon from the workbench top bar, sidebar drawer, and phone dock; clicking the pm mark on the left rail returns to Devices (or Workspaces in local mode).
- Organizations now appears alongside Devices and Sharing in the Devices top navigation and is always shown in the account menu for signed-in Relay users.
- A new thread, workspace or device share starts only after the person you share with accepts it in their inbox. A link to a share they have not accepted asks them to accept or decline first.
- **Make admin** now sends the member an admin invitation; they become an admin when they accept it.
- **Organization pages.** One header with the tab's main action, a summary row, and the tabs Devices & Sandboxes (the default), Members (search, filters, invite window), Projects, Activity (filters, relative times) and Settings (name, safety codes, the Dokploy provisioner and a danger zone for leaving or closing). Devices you reach through an organization also appear on the Devices page and in the device switcher.
- The sandbox image includes `sudo`. In the Standard profile processes still run as user 1000 and can `sudo apt install`; Locked keeps the read-only, no-new-privileges container of earlier versions.
- Thread execution environments are removed: the Isolated environments view in the thread panel, the environment choice in New thread and isolation requests are gone, and every thread runs on its device. Saved Dokploy connections are kept and serve sandboxes; old environment containers in Dokploy (`pockymoe-env-…`) are no longer managed and can be deleted there.

**Known limits**

- Shares and access granted before this version stay active without being accepted.
- A terminal runs as the device owner's system account, so a workspace-scoped organization device that grants it reaches the whole device. On a device that is not protected, such a member could also rename or end the owner's harness sign-in terminal, though not read or type into it.
- Update the relay before sending an org sandbox record with a profile to a provisioner: older relays and provisioners refuse the new fields. Packages installed with `sudo` are lost when a sandbox is rebuilt.

Update a device from Settings → Check/Update.
