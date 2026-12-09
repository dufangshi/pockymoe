The device-wide Pull requests page is gone; Sharing names the device a share action needs; Workspaces show when they were added and last opened.

**New**

- **Added and last opened.** Each workspace card says when it was added and when you last opened it or one of its threads, as relative times. Hover or tap the line for the exact times.
- **Sort workspaces.** Pinned workspaces stay first. The rest sort by last opened, date added or name. This browser remembers the choice, and it also orders the new-thread window's workspace field and the split picker.

**Changed**

- **No device-wide Pull requests page.** The Pull requests entry under Workspaces, its page and the Git panel's "All PRs" list are removed, so the device no longer reads the pull requests of every repository it knows. PRs stay in each thread's Git panel: linked PRs, browsing the thread's repository, and the full review. Saved views of the old page are deleted on upgrade.
- A share's **Edit permissions** and **Revoke** are disabled with the reason when a device they need is offline, naming it ("Not reachable now: Old Mac"). A failed check says **Can't check on {device}**.
- When this browser hasn't unlocked your account, one line above your shares says so with **Unlock**, instead of a mark on every share.

**Fixed**

- **Shared by me** no longer opens with two anonymous **Unavailable** marks when some protected device of your account is offline. Viewing your shares needs no device; the leftover-grant check skips offline devices quietly.
- The "Opened" time on a workspace card was really the time the workspace was added, and it never changed.

Update a device from Settings → Check/Update.
