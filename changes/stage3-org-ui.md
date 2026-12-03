Summary: Devices join an organization directly, and the organization pages are redesigned
New: **Organization devices.** A device owner in an organization adds a device
  (or one workspace) to it with a signed ceiling: threads, files, new threads
  and, optionally, the terminal. Admins choose who sees it (everyone, some
  projects or some members), the default access and per-member exceptions,
  always within the owner's ceiling. The relay and the device both enforce it.
  The terminal opens only when both the owner and an admin allow it; shares
  and projects never open it.
Changed: **Organization pages.** One header with the tab's main action, a
  summary row, and the tabs Devices & Sandboxes (the default), Members (search,
  filters, invite window), Projects, Activity (filters, relative times) and
  Settings (name, safety codes, the Dokploy provisioner and a danger zone for
  leaving or closing). Devices you reach through an organization also appear on
  the Devices page and in the device switcher.
Known limits: A terminal runs as the device owner's system account, so a
  workspace-scoped organization device that grants it reaches the whole device.
  On a device that is not protected, such a member could also rename or end
  the owner's harness sign-in terminal, though not read or type into it.
