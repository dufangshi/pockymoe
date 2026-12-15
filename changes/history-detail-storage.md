Changed: Large command outputs and file diffs now take less space when they
  compress well. The Supervisor converts older entries in the background
  without discarding their contents or changing your cleanup settings.
New: The storage scan API estimates how many history bytes cleanup would save.
  With automatic cleanup off, it previews a 30-day cutoff.
Known limits: The first upgrade of an existing Rust device needs space for
  one private backup beside its database. Older Supervisors need the
  pre-upgrade copy or an offline export to read the history.
