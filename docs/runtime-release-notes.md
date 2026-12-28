Approvals and questions you can always catch, and an easier way through threads, files and Git

**New**

- **Approvals and questions above the composer.** What an agent waits for now sits right above the message box, on phones too: the whole command, the change as a diff, or the full plan, one request at a time. You can deny and say what to do instead, a half-written answer is kept, and an answer that did not get through says so and can be sent again.
- **What was decided stays in the conversation.** Under each command or edit you allowed or denied it says so, with your words; answers to an agent's questions stay readable after the turn folds.
- The sidebar and the bell say what a thread waits for ("Approve: npm test"), and the bell can allow or deny a plain command without opening the thread.
- When a usage limit ends a task, the thread shows when it resets and can continue by itself then, if you switch that on.
- Each subagent is one line in the conversation: its task, what it is doing now and for how long. Its own commands are inside, and its name opens its window.
- **Permissions in the composer.** Threads still start with full access. The lock in the message box switches a thread to "Ask first" and back at any time, and the new-thread window can start one that way.
- **Mention a file with @.** Type `@` and a few letters to pick a file of the thread's folder; its path goes into the message.
- **Your last prompt with the up arrow.** In an empty message box ↑ brings back what you sent before, ↓ goes forward again.
- **The agent's plan above the composer.** While a turn works through a plan, a small chip shows how far it is and the current step; press it for all steps.
- The commands `/model`, `/effort`, `/permission` and `/side` open the controls of the same name, and on a computer the message box shows the thread's branch.
- The subscription meter turns amber when you would run out before the reset, and says when.
- **Changed words stand out in diffs.** In the conversation, on request cards and in the Git panel, the words that changed within a line have a deeper background.
- **Comments on diff lines.** Press + on a line in the Git panel or in the conversation's diffs (tap its number on a phone) and write under it. Comments collect with your quotes as annotations in the prompt.
- Annotations can be sent to another thread from their ⋯ menu.
- **The file tree shows what changed.** Files with uncommitted changes carry the same letter as in Git, and folders with changes inside a small dot.
- **Open a file in a tab.** Open in tab in a file's ⋯ menu shows it across the conversation's width, in a tab beside its thread; reloading the page brings it back.
- **Uncommitted changes at a glance.** The tab bar (on a phone, More) shows how many lines a thread has uncommitted and opens them in Git.
- A finished turn's changed files are a button, and a file that is still uncommitted opens in the Git panel from its row.
- **Find in the terminal.** Ctrl+F (⌘F on a Mac) or Find in its menu searches the terminal's output.
- **File paths and web addresses in the terminal are links.** A click opens the file in the viewer at its line; only files that exist in the workspace are links.
- **Every prompt at hand.** A long thread shows a column of short ticks along its left edge, one per prompt: point at one to read it, press it to go there, even when that part of the thread is not loaded yet. On phones, the list button above the message box, or holding the previous/next arrows, lists every prompt.
- **What a thread is about, without opening it.** Resting on a thread in the sidebar shows its branch, latest changes, model and how the last answer ends. On phones the same lines are under the title in the thread's ⋯ menu.
- **Ctrl+K (⌘K) in the browser too.** It lists your recent threads and the page's actions, such as a new thread, the terminal, files, Git, the thread map and the theme, with their shortcuts; typing filters them and searches messages. The search button and the phone's search open the same list.
- **Step through what you searched.** Finding text in a thread (Ctrl+F, ⌘F) shows "3 / 12" and goes to the next or previous result with Enter and Shift+Enter or two buttons, including results in parts of the thread that are not loaded.

**Changed**

- Messages you queued no longer run by themselves after you stop a task or it fails. They wait above the message box; send them on, edit them or clear them.
- A turn that failed or was interrupted says so on its work line, and the latest failed one has a Retry button.
- Lasting permissions moved into a small menu beside "Allow once", and commands that cannot be undone ask once more. Three or more questions are asked one at a time.
- A thread that needs an approval or an answer says "Waiting for you" in the sidebar, tabs, thread map, phone bar and bell instead of looking busy.
- Approvals no longer expire while the turn waits for you.
- Long model lists fold older versions into one row, and the phone's model sheet has the permissions too.
- New words of an answer fade in softly while it is written.
- In a narrow files panel, opening a file folds the tree away; the button in the file's header brings it back beside the file.
- The file tree no longer lists `.git`, and the pane beside it is called Editor, so Preview names one thing.
- Stage, unstage and discard buttons in Git have full-size touch targets.
- On a computer the commit message box is directly above the changed files, however narrow the Git panel is; on a phone it stays at the bottom.
- **The new-thread window starts with your message.** The prompt box comes first and is at least five lines high; device, workspace, agent, model, permission and worktree are one row of small buttons with their current values. An agent that is not installed, not signed in or has no models says so, with the way to fix it.
- Closing the new-thread window asks first when you have written a prompt.
- **Settings say where they are kept.** The tabs stand under "This browser", "Account" and "Device: name". Without a relay, model prices moved to Upstreams and the Device tab is now called Supervisor.
- Usage views with nothing to show say why (no turns in this time, device offline or too old, no model prices) and offer the next step, instead of empty charts and zeros.

**Fixed**

- A message whose confirmation got lost was reported as not sent, and sending it again ran it twice.
- Edits you denied, or that failed, were counted as edited files.
- Tool forms mixed up their field order, hid yes/no questions and optional fields, and sent numbers as text.
- Deleting a conversation removed what it had used from the statistics.
- Opening a folder in the file tree took a double click on a computer.
- Claude's long commands were cut to 400 characters in the request, so you could approve a command without seeing its end.
- When the VS Code tunnel exits on its own, the message always includes the last line it printed, which is usually the reason.
- Opening a search result far back in a thread put it above newer parts out of order and hid that turns were missing; the gap is now shown and can be loaded.

**Known limits**

- @ needs this version on the device.

Update a device from Settings → Check/Update.
