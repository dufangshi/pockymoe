Registration links can be copied again; Ask aside keeps its conversations and streams answers; Sidebar thread titles get the row's width; The unlock window is always on top.

**New**

- **Copy a registration link again.** In the Relay admin console, an active registration link's ⋯ menu opens the link again with Copy at the bottom; a new link opens in the same window.
- **Several asides per thread.** Ask aside keeps its conversations in tabs, like terminals: start a new one, switch, rename, close or clear all. They stay with the thread across thread switches, reloads and your other devices, and are deleted with the thread. They never become part of the thread or its search.
- **Answers stream, with Stop.** An aside shows what it is doing and the answer as it is written; Stop keeps what was written and offers Retry.
- **Who answered.** Each answer says which harness, model, effort and saved upstream answered it, how long it took and how much of its prompt was cached.
- **Reopen Ask aside.** A small chip beside the turn navigation above the composer reopens the asides and shows when one is answering or has a new answer; on a phone the entry is in the thread tools.

**Changed**

- **Users › Registration links** is a list like Users: search by link ID or account, filter by status, sortable columns and pages.
- **Longer titles in the sidebar.** A thread row's title has the whole first line: the agent-thread count moved to the end of the second line, and on a computer the ⋯ shows only when you point at the row, focus it or it is the current one, fading the title's end instead of shortening it.
- On a phone, an open thread is taken off the list from its ⋯ menu (Remove from open threads); the row no longer has its own ✕.

**Fixed**

- Ask aside failed on long answers through the Relay (the request gave up after 30 seconds) and showed nothing while it waited.
- A failed aside now says why, in the harness's own words, with Retry.
- DeepSeek Harness asides showed their whole answer only at the end.
- The phone drawer no longer scrolls as a whole beside its lists after opening a conversation's agent threads.
- **Removing a device no longer gets stuck.** The password window an action waits for (unlock, identity check, share review, confirmations asked during an action) now always opens above the window that started it, takes the keyboard, and Esc or Later cancels the action and gives that window back with the reason.

**Known limits**

- Links created before this release cannot be copied again; they can still be revoked.
- Codex answers an aside in one piece, so a Codex aside shows Thinking… until the answer is complete.
- Ask aside needs this Supervisor version; an older Supervisor offers no Ask aside in the updated Web.

Update a device from Settings → Check/Update.
