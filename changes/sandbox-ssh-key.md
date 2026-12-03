Summary: Persistent sandboxes can use an SSH key for Git
New: **SSH key for Git in persistent sandboxes.** The New persistent sandbox
  window lists the keys in `~/.ssh` with their fingerprints as one sign-in
  pick, and `pockymoe sandbox create --sign-in ssh[:PATH]` does the same. The
  key and `~/.ssh/known_hosts` are mounted read-only; Git in the sandbox uses
  only that key, never an SSH agent, and remembers new hosts in the sandbox.
Changed: A symlinked `~/.ssh` (or home) can no longer be mounted into a sandbox
  through its resolved path.
Known limits: Agents in the sandbox can read and copy the mounted key; use a
  dedicated deploy key. Keys with a passphrase are refused, and a key must have
  mode 600, its `.pub` beside it, and belong to UID 1000.
