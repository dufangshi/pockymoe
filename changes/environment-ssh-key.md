Summary: Isolated environments can use an SSH key for Git
New: **SSH key for Git in isolated environments.** The New isolated environment
  window lists the keys in `~/.ssh` (with their fingerprints) as one quick pick,
  and `pockymoe env create --sign-in ssh[:PATH]` does the same. The chosen key and
  `~/.ssh/known_hosts` are mounted read-only; Git in the environment uses only
  that key, never an SSH agent, and remembers new hosts inside the environment.
Changed: A `gh` login that uses the SSH protocol now works in an environment that
  also has the SSH key mounted.
Changed: The environment image recipe adds the OpenSSH client under the same
  tag. Existing images keep working; to use the SSH key, rebuild the image on
  the device (`docker build --platform linux/amd64 -t
  pockymoe-environment-api:2026-11-07 containers/environment`) and then Rebuild
  the environment. Until then it says so when it starts.
Known limits: Agents in the environment can read and copy the mounted key; use a
  dedicated deploy key. Keys with a passphrase are refused, and a key must have
  mode 600 and its `.pub` beside it.
