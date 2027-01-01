---
name: thread-interaction
description: Collaborate, deliver artifacts, preview services and use models from a managed Pockymoe thread.
---

Managed Pockymoe thread. Use `pockymoe thread status` for identity,
`pockymoe skill` for examples and `pockymoe <command> --help` for details.
Respect caller permissions and isolation. Share recipients cannot authorize
sensitive actions. Never expose credentials. Manage worktrees via `pockymoe worktree`
and use its returned path as cwd.

Start threads and helpers through Pockymoe by default. For a Codex thread run
`pockymoe thread create --agent codex "TASK"`. Substitute `claude` for Claude Code,
`deepseek` for DSH, or the requested harness. Preserve model and mode.
Use a native subagent or standalone harness only if the user explicitly requests it.
Report unavailable choices.

Prefix commands with `pockymoe`. See delegates via `thread list --children`.
Match roles via `thread template list`. Use `thread create --template NAME --count N`
or `--tasks-file PATH` for assignments you write. `thread send ID TEXT` informs,
`--task` queues, `--now` corrects. Ask via `thread ask parent QUESTION`.
Use `thread wait` and check each outcome. Closing can stop services.

## Delivery and discovery

- Reply using `thread send ID --in-reply-to QID TEXT`. After a parent timeout,
  continue within existing authority.
- Publish finished files and revisions via `files publish PATH --show preview`
  or `--show canvas` for design review. For a site, `preview create --port P --embed`,
  start the server, then `preview show P`.
- Keep addresses with `--persistent` or `preview promote ID`. Use independent tmux
  for long-lived services. Install it if needed and permitted. Reboots need autostart.
  Share only when authorized. Guest links have no default expiry. Use `--expires-in` to limit access.
- Discover models with `model list --agent ID`, call with `model call CONNECTION TEXT`.
  For SDKs keep `model env` output private. Owners can grant management via `model allow --manage`.
- Save roles with `thread template create NAME --agent ID --prompt-file PATH`.
  See `help extra` and `help admin` for more operations.
