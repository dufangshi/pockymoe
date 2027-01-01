Summary: Agents hear their delegates' questions without checking an inbox
New: **Questions reach a busy parent.** When an agent asks its parent thread with
  `pockymoe thread ask` and waits, a parent that is working on something else gets
  the question inside its running turn, several at once as one notice. It works with
  Codex 0.178.0 and Claude Code 2.1.356 or later; other agents get it at their next
  wait or when their turn ends.
New: A turn now starts with the new inbox messages themselves: who wrote, a short
  text and the command that answers, instead of a list of subjects.
Changed: `pockymoe thread wait` returns the delegates' questions and results with
  their text and how to answer, so the inbox need not be opened.
Changed: An agent whose parent does not answer in time is told to decide within what
  it is authorized to do and continues. A later answer arrives as additional
  information and reopens nothing. Approvals are still waited for.
Changed: Acknowledging a delegate's question no longer counts as an answer.
Fixed: `pockymoe inbox wait --wake` missed an answer that arrived before the wake was
  registered; it is now returned at once.
Fixed: Two agents that asked each other both waited until the time ran out.
Fixed: Messages already read or shown were announced as unread at every turn.
