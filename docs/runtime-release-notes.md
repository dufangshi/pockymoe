Keep Web tabs in view, wake waiting DSH agents and protect the Linux Supervisor under memory pressure

**New**

- On Linux, the agent receives a warning when its thread's host processes use more than half of physical RAM. The warning does not stop the task.

**Fixed**

- Voice keyboards can revise a sentence after typing it character by character without leaving part of the original sentence in the prompt.
- DSH shows the running subagent count and switches to an hourglass when only subagents are working. Steering then wakes the main agent in the same thread turn.
- Disabled plugins no longer block deletion of saved upstream connections. If a plugin still uses the connection, the error names it.
- The managed systemd service stays running when Linux kills a child process for lack of memory.
- The Web thread view no longer shows a second scrollbar that can scroll the tabs out of view.

Update a device from Settings → Check/Update.
