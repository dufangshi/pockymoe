Summary: Persistent Dokploy sandboxes replace thread execution environments
New: **Persistent sandboxes.** Settings → Persistent sandboxes creates a
  standalone Linux sandbox on your Dokploy without an org: a container with its
  own Pockymoe that keeps running when this device's Supervisor restarts or
  updates. Choose a size, the profile (**Standard development · sudo**, the
  default, or **Locked · read-only**), optional TUN for Tailscale or WireGuard,
  host directories inside the connection's allowed roots and this device's
  Codex, Claude, GitHub, Gemini, Antigravity or DeepSeek sign-ins. Paste a
  Devices → Add device command, from your account or a friend's, and the
  sandbox joins Relay as that account's device. Agents use `pockymoe sandbox`.
New: Org sandboxes take the same Standard or Locked profile and TUN option; the
  admin's signed record carries them.
Changed: The sandbox image includes `sudo`. In the Standard profile processes
  still run as user 1000 and can `sudo apt install`; Locked keeps the read-only,
  no-new-privileges container of earlier versions.
Changed: Thread execution environments are removed: the Isolated environments
  view in the thread panel, the environment choice in New thread and isolation
  requests are gone, and every thread runs on its device. Saved Dokploy
  connections are kept and serve sandboxes; old environment containers in
  Dokploy (`pockymoe-env-…`) are no longer managed and can be deleted there.
Known limits: Update the relay before sending an org sandbox record with a
  profile to a provisioner: older relays and provisioners refuse the new fields.
  Packages installed with `sudo` are lost when a sandbox is rebuilt.
