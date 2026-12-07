Automatic turn checkpoints are gone; "Edit from here" rewinds the conversation; Prompt actions on the whole row, readable agent-thread counts in Terminal, lists that no longer shift, clearer working-directory cards.

**Changed**

- **Edit from here rewinds the conversation.** The pencil under a message asks once (pushes, messages and delegates are not undone; a draft is replaced and queued messages are discarded when there are any), then removes that message and everything after it and puts it back in the composer. Files are never touched; there is no "conversation and files" choice any more.
- **No more automatic turn checkpoints.** Pockymoe no longer snapshots every working copy at the start and end of each turn. The Git panel's "Latest turn" / "Turn N" views, the restore and undo buttons, "View in Git" on a turn, `pockymoe checkpoint` and the MCP turn-diff tool are removed. A turn still lists the files it changed in the conversation.
- After updating, the hidden `refs/pockymoe/checkpoints/` refs are deleted once in the background, a batch per repository, without slowing startup.
- **Your prompt's actions follow the whole row.** Edit from here, fork and copy beside your own prompt now appear while the pointer is anywhere on that prompt's row, not only over its narrow bubble; a tap on the row shows them on touch screens. A reply's actions still belong to the reply.
- **Working-directory cards say whose directory it is.** In the Git panel the thread's own checkout is badged "This thread's directory" (also in the working-directory menu) and lists the other threads there as "Also working here: setup and 16 more"; "and 16 more" opens the full list. Every other card reads "Working here:", and they follow under a toggle, "Other working directories · N".

**Fixed**

- A few labels, the tour's sample conversation and list separators showed hard-coded Chinese or English instead of following the chosen language.
- In the Terminal theme the agent-thread count on the current (inverted) sidebar row disappeared while hovered or pressed, and its running robot was hard to read on the light row in dark mode.
- Opening a conversation's agent threads (or anything else that makes a list long enough to scroll) no longer shifts the sidebar, Git file and history lists, the working-directory sheet, the inbox or settings sideways when the scrollbar appears.

Update a device from Settings → Check/Update.
