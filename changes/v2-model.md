Summary: One list of every model source, and connections that agents can manage
New: **One model list.** `pockymoe model list` shows every saved connection and each
  agent's own sign-in, which models they serve, and the id to use for each agent.
  Filter with `--agent`, `--workspace` or `--device`. It no longer contains keys or
  addresses: scripts that read them from it use `pockymoe model env` instead.
New: **Manage upstreams from the command line.** `pockymoe model test`, `create`,
  `update`, `delete` and `sync`. Agents can use them only after you turn on "Let agents
  and other devices manage upstreams" in Settings > Upstreams. Keys are never shown.
New: **See what a connection is used by before removing it.** The window lists the
  agents, sessions, templates and settings that change. "Force remove and restore
  defaults" puts each agent back on its own sign-in, and says when one needs signing in.
Changed: A connection test says where it stopped (network, certificate, key, model,
  quota) and what to do, and that the upstream may bill it.
Changed: `pockymoe model call` asks a model one question. `model ask` still works.
Fixed: Extra thread upstreams offered in the model menu were missing from the list
  agents see when they create a thread.
