Managed teams across devices, long-term previews and a simpler CLI

**New**

- **Start a team.** Use `pockymoe thread create --template NAME --count 5` for five idle helpers or `--tasks-file PATH` for tasks you assign. Each member reports its own result. Repeat the same command with its `--request-id` to resume safely.
- Run `thread status` for your current thread, `thread capabilities --view agents` for harness IDs and `--view modes` for plugin modes.
- **Find your delegates.** `thread list --children` shows the IDs, titles, names and states of your direct children across devices. Add `--all` to include closed ones. Agents are instructed to start managed Pockymoe children unless you explicitly request native subagents or a standalone harness.
- A delegate created with `--device` has the same parent controls as a local one. When its device goes offline its state is unverified until the device answers. The depth and 20-thread limits apply across devices. An unavailable root device leaves a partial list and prevents new delegations in its tree.
- `thread send ID TEXT` informs, `--task` queues work, `--now` corrects the current turn, and `thread ask ID QUESTION` waits for an answer. `thread wait` returns questions, instructions for replying, and results. A child whose parent times out is told to continue within its existing authority.
- **Device templates** can carry a preset prompt for the first task. Edit individual fields or sync from another device. A name collision adds the device name to the copy. Missing harnesses, models and DSH modes are reported before creation.
- **Keep a port mapping** with the pin in Port mappings, `preview create --persistent` or `preview promote`. Public and passphrase links now last until revoked unless you set an expiry. The count shows usable mappings. If a different service takes a kept port, forwarding pauses until you confirm it with Bind again or `preview rebind`.
- **Discover models** with `model list`. Filter by agent, device or workspace. Listings omit keys and addresses. Scripts that need an SDK configuration should use `model env`. `model call` replaces `model ask`, which still works.
- Manage upstreams from the CLI. Enable agent management in Settings > Upstreams. Test a connection on demand, review dependencies before deleting it and restore harness defaults with **Force remove and restore defaults**. A connection test may incur upstream charges.

**Changed**

- The CLI starts with seven command groups. See `pockymoe help extra`, `pockymoe help admin` and `pockymoe skill`. Use `-h` for common options or `--help` for details. Create a child directly with `thread create --agent codex "TASK"` or pass `-` to read a task from standard input. Existing message options still work.
- The `pr`, `issue`, `command`, `sandbox` (including `env` and `environment`) and `fs` CLI entries have been retired. The Git panel, persistent sandboxes, automation and peer transfers remain available.
- Manual compaction leaves a notice in the conversation. The meter shows the new usage when the harness reports it, and failures can be retried from the composer.
- Open a device's compact workspace list directly from its thread map card. Browser tabs show the thread's harness icon with a status badge.

**Fixed**

- A correction could reach the next Codex turn. Unconfirmed corrections are now reported and the same request never sends them twice.
- Reading a question no longer answers it. A reply that arrives before a wake is registered is returned immediately. Expired questions never wake a parent.
- Extra thread upstreams in the model menu now appear in the agent's model choices. The template menu responds to clicks and keyboard navigation in Settings.
- Dictation could leave part of a sentence twice after a word correction, or put text at the start of an earlier paragraph.
- Long model names and changes to reasoning effort no longer shift controls in the new thread window.

**Known limits**

- Mid-turn question notices require supported native sessions (Codex 0.178.0+ or Claude Code 2.1.356+). Other sessions get questions at their next wait or when idle. The Web thread list remains local to its device. Update both devices for cross-device delegation or template sync.
- Long-term mappings keep the address. Run the service separately. Automatic recovery of a restarted process requires a verified systemd service. Update both the device and Relay for long-term guest links.

Update a device from Settings → Check/Update.
