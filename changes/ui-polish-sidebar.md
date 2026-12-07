Summary: Prompt actions on the whole row, readable agent-thread counts in Terminal, lists that no longer shift, clearer working-directory cards
Changed: **Your prompt's actions follow the whole row.** Edit from here, fork and copy
  beside your own prompt now appear while the pointer is anywhere on that prompt's row,
  not only over its narrow bubble; a tap on the row shows them on touch screens. A
  reply's actions still belong to the reply.
Fixed: In the Terminal theme the agent-thread count on the current (inverted) sidebar
  row disappeared while hovered or pressed, and its running robot was hard to read on
  the light row in dark mode.
Fixed: Opening a conversation's agent threads (or anything else that makes a list
  long enough to scroll) no longer shifts the sidebar, Git file and history lists, the
  working-directory sheet, the inbox or settings sideways when the scrollbar appears.
Changed: **Working-directory cards say whose directory it is.** In the Git panel the
  thread's own checkout is badged "This thread's directory" (also in the working-directory
  menu) and lists the other threads there as "Also working here: setup and 16 more";
  "and 16 more" opens the full list. Every other card reads "Working here:", and they
  follow under a toggle, "Other working directories · N".
