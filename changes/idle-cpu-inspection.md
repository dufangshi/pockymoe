Fixed: **Less CPU while harnesses wait.** Every loaded harness was checked for
  an exit ten times a second, and with Context Inspection on, a running Codex
  prompt read its trace folder forty times a second, also while it waited for an
  approval or a plan review. A harness exit is now noticed when it happens
  without checking, and the Codex trace is read when Codex reports token usage,
  with a fallback that slows to once every 2 seconds while nothing changes.
