Fixed: Removing a workspace left agent threads working in other workspaces out
  of every thread list, though the CLI still found them. They are now kept as
  conversations of their own.
Fixed: Removing a workspace now stops the agents running in it, and keeps their
  usage in the statistics.
Fixed: A workspace now shows conversations with agents working there even
  when the parent works elsewhere. Deleting a parent keeps remaining
  delegates reachable from their workspaces.
