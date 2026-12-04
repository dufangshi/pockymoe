Summary: Leftover diagnostic files are cleaned up and Claude usage survives format changes
Fixed: Context Inspection trace folders left behind by a Supervisor that was
  killed or crashed, or by an earlier version, are deleted when the Supervisor
  starts. A device that collected tens of thousands of them gets the space back.
Fixed: Deleting a workspace now also deletes its threads' context step records,
  and records of threads that no longer exist are removed by the hourly
  maintenance.
Fixed: The daily disk cleanup removes the update folders the retired npm
  launcher left in `updates/` (about 12 MB each).
Fixed: If Claude Code changes the format of its session files, native Claude
  turns are still counted, from Claude's live output, instead of showing no
  tokens or cost.
Fixed: Commit and pull request text written by Claude no longer leaves an
  empty folder in `~/.claude/projects` on every use.
