New: **Device templates.** Save a harness, model, reasoning effort and DSH run mode in Settings → Templates or from the CLI. Copy individual templates from another device and reuse them with `thread create --template`.
New: `thread capabilities` and `thread modes` discover the target harness and its plugin modes. A requested run mode must be confirmed before the first task is sent.
Changed: CLI-created threads, including detached threads, now start with full access. The `--approval-mode` flag was removed.
