Summary: Simpler ways for agents to message each other, with honest receipts
New: **One command per intent.** Agents write `thread send ID TEXT` to inform, `--task` to queue later work, `--now` to correct the running turn and `--in-reply-to` to answer, and `thread ask ID QUESTION` to wait for an answer. Long text comes from stdin with `-`. The older options keep working.
New: The receipt of a correction says what the agent's harness did with it: taken into the turn, held until an open approval or question is answered, or used to wake an agent waiting on its subagents.
Changed: A correction that the harness did not confirm is reported as unknown, and repeating the request never sends it twice.
Changed: An answer can only go to the thread that asked. The error names the right recipient.
Fixed: A correction for a Codex turn that had just ended could reach the turn after it.
