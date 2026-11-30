Organizations and projects in the Web, and VS Code in the thread dock.

**New**

- **Organizations and projects.** An organization is a group of accounts with admins; a Relay operator creates it and names its first admin. Admins create projects, invite people (both sides check a safety code), add them to projects as viewers or contributors, and promote or remove admins — every change is signed in the admin's browser with their account key. Find it under Organizations in the account menu.
- **Devices in projects.** "Add to project…" on a device (or a few of its workspaces) gives that project's members access up to the ceiling you choose, optionally only after you approve each member. A protected device verifies every organization record itself and never trusts the Relay's word for it; removing a member ends their access at once. Devices you reach through a project are grouped in the device switcher, and each project has its own page.
- **VS Code in the thread dock.** The VS Code plugin (Settings → Plugins, Linux devices) runs the open-source openvscode-server and shows it beside a thread, opened at the thread's folder. Only the device owner gets it, like a terminal. It stops after 15 idle minutes.
- **`pockymoe device projects`, `project list`, `project show`** show which projects a device belongs to.

Update a device from Settings → Check/Update.
