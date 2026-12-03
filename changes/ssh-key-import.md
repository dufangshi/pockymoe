Summary: Import an existing SSH key
New: **Import SSH key.** A sandbox's Git section has **Import SSH key…**: paste a
  private key or pick its file, and the device installs it at ~/.ssh/id_ed25519,
  id_ecdsa or id_rsa. The key travels only over the encrypted device channel and is
  never shown again; replacing a key of the same type asks first. Keys with a
  passphrase are refused, because agents cannot type it.
