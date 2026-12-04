Summary: Idle devices use far less relay bandwidth
Changed: **Less relay traffic.** A device now tells the relay only what changed
  (a new conversation, a turn starting or ending, a port mapping) instead of
  repeating its whole conversation list every 3 seconds. An idle device with a
  few hundred conversations sent about 1 GB a day that way; it now sends a few
  megabytes. Update the relay before your devices, as usual.
Known limits: A conversation imported, forked or deleted without a turn reaches
  the people you share its workspace with within a minute.
