# Retired CLI adapters

These sources are kept outside the binary's module tree for possible use in a
separate plugin or another integration. They do not register commands, aliases
or help topics. Their examples and tests describe the retired interfaces.

| Retired names | Preserved adapter | Active dependencies |
| --- | --- | --- |
| `pr`, `issue` | `source_control.rs`, `pr.md` | The Git panel, reviews, saved watch state, and worktree management still use the source control service. |
| `sandbox`, `env`, `environment` | `environments.rs`, `sandboxes.md` | Settings and organization sandboxes use the existing device API. Keep container startup and update commands available to deployed images. |
| `command` | `command.rs` | Controlled runs remain available through the authenticated thread HTTP API. Automation triggers and execution records still use the runner. |
| `fs` | `fs.rs` | Peer transfers, verified downloads and attachment handling continue in the Supervisor. |

`entrypoints.rs.txt` preserves the registration and dispatch excerpts. The
combined command executor and filesystem files also need their former imports
and tests when adapted. Reuse the service authorization checks for any new
integration. Removing CLI entry points changes neither stored data nor HTTP
access controls.
