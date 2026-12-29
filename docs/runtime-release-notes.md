Inline prompt cards and steadier dictation, per-thread upstreams, and accurate running statuses

**New**

- Choose **Persistent** after Ultra for long-running Codex work when the model offers it. Codex model overrides in Settings → Upstreams also support `persistent`.
- **Thread upstreams.** Add or remove connection tiles in Settings → Upstreams and choose a model per native Codex or Claude Code thread, alongside native sign-in, without changing the device default.

**Changed**

- On iPhone and iPad a backspace that arrives ahead of a pending dictation insert is applied to that insert first. The editor no longer removes similar-looking sentences.
- Photos, files and quotes appear as clickable cards between the words of a prompt on phones, tablets and desktop. Undo and redo restore them in place.
- On the Devices page every number says what it counts, and the counts follow the devices as things happen instead of once a minute.
- **Running icons move smoothly.** Rings turn steadily instead of taking a step every three seconds. Nothing moves while the page is hidden.
- The model picker puts upstreams first and keeps **Switch harness** beside search. Native Codex and Claude Code no longer have duplicate ACP choices in the owner's pickers. Existing ACP threads keep working.

**Fixed**

- Pasting multiple lines after a photo keeps the final line visible on iOS.
- Dictation could leave a partial copy when a keyboard retracted words before delivering them in pieces. Editing a candidate on the last line could make a long prompt jump.
- A task that stopped when its device restarted, or when its agent process went away, stayed "running" in lists until somebody opened the thread. The device now finds out by itself within seconds and shows it as interrupted.
- A device card could count threads as running that were closed or whose outcome was unknown. Such a thread shows a dashed ring and is not counted.
- A list could keep showing a thread as running although the device already reported it stopped.
- The running ring on a phone's Devices page was nearly invisible in dark mode.
- The model picker's side rail scrolls vertically without drifting sideways. Long upstream names keep both ends visible, with the full name above the models.

Update a device from Settings → Check/Update.
