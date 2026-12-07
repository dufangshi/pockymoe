Deleting a large thread no longer takes the device offline; New thread and Add workspace are always a window, with a device picker.

**New**

- **Choose the device in the New thread window.** A Device picker above Workspace starts on the current device and lists your devices and those shared with you; an offline device, or a share that does not allow new threads, stays listed but greyed, with the reason on its mark. Switching device reloads that device's workspaces, agents and models and keeps your prompt and title. The new thread opens on the chosen device.
- **Add a workspace without leaving New thread.** The `+` beside Workspace opens the Add workspace window on top for the chosen device; once added, the new workspace is selected.

**Changed**

- **New thread is always a window.** Every New thread button (the empty workspace, the workspace and thread sidebars, the map and devices bar, device and workspace menus, a pull request review's question) opens the same floating window over the page you are on. Links to `/threads/new` open that window over the workspace's threads page. In the desktop app the form no longer gets cut off: the window scrolls in the middle and keeps Cancel and New thread visible.
- **Add workspace is a window too.** New folder, Existing path and Git repository are one segmented choice, a wrong path or URL is pointed out under the field when you leave it, cloning says that it is still running, and the window names the device it adds to. Links to `/workspaces/new` open it over the workspaces page.

**Fixed**

- **Deleting a large thread is immediate.** The thread disappears at once and its history and checkpoints are cleaned up in the background. Before, deleting a long thread with many checkpoints could keep the device busy for minutes, show the delete as failed and take the device offline until it reconnected.
- A device that was busy but awake no longer drops its relay connection as if it had been asleep.
- The display label of a new workspace stopped following the path or URL after the first one was typed.

Update a device from Settings → Check/Update.
