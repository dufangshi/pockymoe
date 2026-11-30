The Git panel is rebuilt around a first-time user, schedules move into the thread dock, and isolated environments need only a name.

**New**

- **One thread dock.** Git, Isolated environments and Schedules share the right dock behind a single rail entry; the dock remembers the last view.
- **Git panel.** Diffs have syntax highlighting and line numbers. The header says which repository, working directory and branch you are looking at. History starts with an overview of every working directory (worktree) and the thread working in it. A notice under the header explains a merge conflict, a detached HEAD, a missing directory or an offline device and offers the way out.
- **Sync choices.** A diverged branch asks whether to merge, rebase or only fetch; a pull with local edits can stash, pull and restore. Conflicted files get their own group, with "Mark as resolved", "Ask the agent to resolve" and "Abort merge".
- **Commit.** One commit control. The ✨ button says which model writes the message. Amend pre-fills the last message and warns before rewriting a pushed commit. Stashes have a list; "New branch…" takes a base branch; a turn's changes can be restored one file at a time.
- **Pull requests.** One detail view in the dock, with Open / Merged / Closed / All filters; "All pull requests" stays in the dock.
- **Schedules.** The dock lists this thread's schedules first, with bulk pause, resume and cancel. Schedules whose thread is gone can be cancelled.
- **Isolated environments.** Settings show whether the local Dokploy is running, its version and an update button. A new environment needs no fields: name, CPU, memory and disk limits are optional, mounted directories are checked as you type, and installed tools' sign-ins (Codex, Claude Code, GitHub CLI and others) can be mounted with one click. Agents create and manage their own environments with `pockymoe env`, without an approval step.
- **Usage statistics.** Trends use rolling windows (last hour, 24 hours, 7 days, 30 days, all, or a custom range) instead of resetting at midnight.
- **Thread messages.** `pockymoe thread send --kind task` takes `--now` (into the running turn) or `--after-turn`; an agent's task to a running thread without either is refused, so a correction is never queued behind the work it corrects. A thread can redirect its own delegates without `--interrupt-reason`.

**Changed**

- Commits and pushes started from the Git panel now run the repository's own Git hooks; a hook that rejects a commit shows its output next to the commit box. Other Git commands the Supervisor runs still skip hooks.
- Discard confirmations name the file or block, and say when an untracked file is deleted for good.

**Fixed**

- Checked checkboxes were invisible in several windows.
- Images embedded in a conversation sometimes showed "could not load" over the relay.
- Switching the working directory in the Git panel could spin forever.
- "All changes" hid staged files when unstaged files existed.
- The split diff overlapped long lines.
- The History overview attributed every working directory to the thread you were viewing.
- A thread opened from a list could miss its model list until reloaded.
- A confirmation opened from inside another window could appear behind it.

**Known limits**

- Antigravity, Cursor and Copilot keep their sign-in in the system keyring, so it cannot be mounted into an isolated environment.
- A disk limit is not enforced where Docker's storage driver has no quotas (for example overlayfs); the window says so.

Update a device from Settings → Check/Update.
