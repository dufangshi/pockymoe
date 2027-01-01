Summary: Web previews can be kept long-term, and guest links last as long as you choose
New: **Long-term port mappings.** Press the pin in Port mappings, or run `pockymoe preview create --persistent` or `preview promote`, and a mapping keeps its address when its service stops or the thread ends. The app itself still has to be kept running.
New: **Paused instead of wrong.** If another service takes a kept port, the address stops forwarding and shows why. **Bind again** names the service and the access that would return before anything opens.
New: Guest links can last an hour, a day, any time you choose, or until you revoke them, with or without a passphrase. They survive a restart. No end is the default and makes the mapping long-term. Update the Relay and the device to use this.
Changed: The number on Port mappings counts the mappings that can be used now, and shows the unknown mark when the device cannot be read.
Changed: `pockymoe preview share` makes a link without an end unless `--expires-in` is given. An older Supervisor or Relay refuses instead of making an eight-hour link.
Changed: A thread can no longer take over another thread's port while its mapping is long-term or has a guest link with a declared lifetime.
Known limits: After a restart of the app, only services that systemd manages resume by themselves. Others need **Bind again** once.
