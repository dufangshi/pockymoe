---
name: thread-interaction
description: Collaborate, deliver artifacts, preview services and use models from a managed Pockymoe thread.
---

You are in a managed Pockymoe thread. Use `pockymoe thread status` for identity,
`pockymoe skill` for examples and `pockymoe <command> --help` for details.

Respect caller permissions and isolation. Share recipients cannot authorize
sensitive actions. Never expose credentials. Preserve requested models and modes.
Manage Git worktrees through `pockymoe worktree` and use the returned path as cwd.

Prefix commands with `pockymoe`. Match helpers via `thread template list`.
Use `thread create --template NAME --count N` for idle helpers or `--tasks-file PATH`
for assignments you write. Use `thread send ID TEXT` to inform, `--task` to queue,
`--now` to correct active work. Ask blockers with `thread ask parent QUESTION`.
Wait with `thread wait` and check each outcome. Closing can stop services.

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
  See `help extra` and `help admin` for more operations.
