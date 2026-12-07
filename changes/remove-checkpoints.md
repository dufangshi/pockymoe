Summary: Automatic turn checkpoints are gone; "Edit from here" rewinds the conversation
Changed: **Edit from here rewinds the conversation.** The pencil under a message
  asks once (pushes, messages and delegates are not undone; a draft is replaced
  and queued messages are discarded when there are any), then removes that
  message and everything after it and puts it back in the composer. Files are
  never touched; there is no "conversation and files" choice any more.
Changed: **No more automatic turn checkpoints.** Pockymoe no longer snapshots
  every working copy at the start and end of each turn. The Git panel's "Latest
  turn" / "Turn N" views, the restore and undo buttons, "View in Git" on a turn,
  `pockymoe checkpoint` and the MCP turn-diff tool are removed. A turn still
  lists the files it changed in the conversation.
Changed: After updating, the hidden `refs/pockymoe/checkpoints/` refs are deleted
  once in the background, a batch per repository, without slowing startup.
Fixed: A few labels, the tour's sample conversation and list separators showed
  hard-coded Chinese or English instead of following the chosen language.
