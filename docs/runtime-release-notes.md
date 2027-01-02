Sync tab folders, load devices and workspaces progressively, and reduce history and sync overhead

**New**

- **Other agent threads.** Agent threads whose conversation is no longer on the device, and closed threads left on their own, are folded at the end of This workspace instead of being mixed in with its conversations. You can still open, rename or delete each one there, on a phone too.
- Drag a thread tab over another tab or folder and pause until it highlights. Release to create a folder or join one. Drop near an edge to reorder tabs.
- **Thread tab sync.** Browsers signed in to the same Relay account show the same thread tabs and folders. Changes made offline are merged when the browser reconnects. The Relay stores tab titles and folder names.
- **Settings → Preferences → Thread tab sync** can keep one browser's tabs to itself. Folders stay shared, and its own tabs are backed up separately.
- Tabs opened before this update move over when your account can reach them. Settings offers **Import** for the others, after checking with their devices.
- After clearing browser data or changing devices, **Find another browser's tabs** adds the tabs that browser had backed up, without replacing any.
- **Restore an earlier layout** brings back tabs and folders from the last 30 days. Permanently deleted threads do not come back.

**Changed**

- Opening Pockymoe asks a device running 0.14.55 or later only about threads that wait for you or just ended, instead of about every open thread. Older devices are read as before.
- The number beside This workspace counts conversations only.
- After a reload, This workspace shows the last known list at once where the browser has one, and no longer waits for the thread's models and capabilities before it updates.
- An open page that follows your account's thread tabs now asks the Relay only whether they changed, and downloads them only when they did. Several windows that wake at once share one read.
- **Thread map.** Each device appears by name while loading. You can open threads on one device while others are still responding, see when a device is showing cached threads and retry a failed read.
- Loading a workspace and checking a device's health now read the current turn status directly, so long thread histories have less impact on both.

**Fixed**

- A thread started while the page was still loading could be missing from the thread list for up to a minute, and answering one of two requests could hide the other.
- This workspace showed "1" while its list was still loading. It now shows a loading ring, and a reason with Retry if the list cannot be read.
- Opening a thread on another device or in another workspace could briefly list the previous workspace's threads under This workspace.
- Thread menus keep their actions in place while session details and permissions load.
- Draft pencils in tab folders match the size and color of those on tabs.
- With many deleted threads or many changes waiting to be sent, opening, closing or moving a thread tab could freeze the page for a moment.
- Tab changes made during a long time offline could pile up in the browser without end, and more than 1,000 deleted threads at once were never synced.
- Tabs stopped following the account after the computer's clock was set back.
- Tab changes waiting to be sent could be lost on a reload when the browser's storage was full.
- Device cards now show a dash for an unknown thread or workspace count while the first list loads.
- Large histories could delay new messages and thread lists while the Supervisor calculated activity and costs for the map.
- Every finished turn rewrote a temporary copy of the whole turn history on the device's disk, tens of megabytes on a device with a long history, and briefly held up other threads while it did. It now reads only the turns that changed.

Update a device from Settings → Check/Update.
