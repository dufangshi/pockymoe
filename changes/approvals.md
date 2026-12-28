Summary: Approvals and questions are caught wherever you are
New: **Approvals and questions above the composer.** What an agent waits for now
  sits right above the message box, on phones too: the whole command, the change as
  a diff, or the full plan, one request at a time. You can deny and say what to do
  instead, a half-written answer is kept, and an answer that did not get through
  says so and can be sent again.
New: **What was decided stays in the conversation.** Under each command or edit you
  allowed or denied it says so, with your words; answers to an agent's questions stay
  readable after the turn folds.
New: The sidebar and the bell say what a thread waits for ("Approve: npm test"), and the
  bell can allow or deny a plain command without opening the thread.
Changed: Messages you queued no longer run by themselves after you stop a task or it fails.
  They wait above the message box; send them on, edit them or clear them.
New: When a usage limit ends a task, the thread shows when it resets and can continue by
  itself then, if you switch that on.
New: Each subagent is one line in the conversation: its task, what it is doing now and for
  how long. Its own commands are inside, and its name opens its window.
Changed: A turn that failed or was interrupted says so on its work line, and the latest
  failed one has a Retry button.
Fixed: A message whose confirmation got lost was reported as not sent, and sending it
  again ran it twice.
Changed: Lasting permissions moved into a small menu beside "Allow once", and commands
  that cannot be undone ask once more. Three or more questions are asked one at a time.
New: **Permissions in the composer.** Threads still start with full access. The lock
  in the message box switches a thread to "Ask first" and back at any time, and the
  new-thread window can start one that way.
Changed: A thread that needs an approval or an answer says "Waiting for you" in the
  sidebar, tabs, thread map, phone bar and bell instead of looking busy.
Changed: Approvals no longer expire while the turn waits for you.
Fixed: Edits you denied, or that failed, were counted as edited files.
Fixed: Tool forms mixed up their field order, hid yes/no questions and optional
  fields, and sent numbers as text.
Fixed: Deleting a conversation removed what it had used from the statistics.
Fixed: Opening a folder in the file tree took a double click on a computer.
Fixed: Claude's long commands were cut to 400 characters in the request, so you could
  approve a command without seeing its end.
