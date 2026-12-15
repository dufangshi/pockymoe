Faster thread reads and lower memory use on connected devices

**New**

- The storage scan API estimates how many history bytes cleanup would save. With automatic cleanup off, it previews a 30-day cutoff.

**Changed**

- Large command outputs and file diffs now take less space when they compress well. The Supervisor converts older entries in the background without discarding their contents or changing your cleanup settings.
- The relay loads lists of devices faster and limits the bytes waiting on each connection. It also checks access again before sending queued events to a browser.
- Long replies generate fewer disk writes while streaming. You can still search every saved part of a reply as it arrives.
- Opening a thread, expanding a turn and exporting selected turns allow the Supervisor to save new output at the same time.
- Large encrypted downloads use fewer round trips over the relay.
- Opening a thread on the web prioritizes the conversation over background lists. Git and Schedules load when you open them.
- Long conversations keep their full text available for browser search and selection while skipping offscreen rendering in supported browsers.

**Fixed**

- Repeated requests through the Relay could steadily increase device memory use and cause duplicate pull request checks.
- Long replies stay expanded as they finish. If you scroll up to read, your place stays steady when the work above the reply folds away.
- An interrupted download now fails if a retry could skip part of the file.
- Long replies with formulas and code no longer reprocess Markdown on every model or toolbar update. Typing, selecting text and scrolling stay responsive.
- HTML downloads keep the conversation and available styles when a font or other optional style resource is missing.

**Known limits**

- The first upgrade of an existing Rust device needs space for one private backup beside its database. Older Supervisors need the pre-upgrade copy or an offline export to read the history.

Update a device from Settings → Check/Update.
