Summary: Leftover diagnostic and update files are cleaned up
Fixed: Context Inspection trace folders left behind by a Supervisor that was
  killed or crashed, or by an earlier version, are deleted when the Supervisor
  starts. A device that collected tens of thousands of them gets the space back.
Fixed: Deleting a workspace now also deletes its threads' context step records,
  and records of threads that no longer exist are removed by the hourly
  maintenance.
Fixed: The daily disk cleanup removes the update folders the retired npm
  launcher left in `updates/` (about 12 MB each).
Fixed: Commit and pull request text written by Claude no longer leaves an
  empty folder in `~/.claude/projects` on every use.
