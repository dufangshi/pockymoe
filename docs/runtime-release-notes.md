Device settings open in a window over the page, the Git panel and the Schedules page are rebuilt, and the turn speed figures are corrected.

**New**

- **Device settings window.** In Relay mode, "Device settings" and every shortcut to a device setting (the model picker's gear, "Set up" in isolated environments) open a window over the current page instead of leaving it. Settings tabs show the last data at once and refresh in the background.
- **Git panel.** One labelled action button that follows the repository's state (Commit, Push, Pull, Sync, Publish), three views (Changes, History, PR) with a scope menu for uncommitted changes, a turn or a comparison, one line per file with stage and discard on the row, and a commit graph across branches in History that shows which thread works on each branch.
- **Turn file changes.** A turn's changed files are in its first line only, counted from the turn's snapshot when there is one, and unfold in place.
- **Schedules.** Aligned rows with the next run in relative time, an enable switch on every row, details with the prompt and recent runs, filters and search, and a new-schedule window that starts from "every day at 09:00" with a live preview.
- **Usage statistics.** Key figures, grouping by model, thread, workspace, device, agent, model family or origin, a usage map, daily trends, and cache hit rate over time per model family. Threads roll their delegates up and show their models.
- **Antigravity.** Subscription allowance in the composer, and steering a running turn.
- **Harness icons** in the default theme's tabs, model picker and thread map; Plum Pocket and Terminal gain art for Antigravity, Qwen and Kimi.

**Fixed**

- Turn speed: the combined speed counts the parent agent's output only, waits and background tools no longer distort model time, the request count is exact where the harness records requests, and harnesses that report once per turn no longer show invented prefill and decode figures.
- Opening a thread responds at once: the clicked tile shows it is opening and the thread page appears within about 200 ms with a skeleton.
- A finished child thread of native Codex or Claude can be deleted after its harness was released.

Update a device from Settings → Check/Update.
