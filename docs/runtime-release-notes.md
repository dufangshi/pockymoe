Device thread templates, DSH plugin mode discovery and safer voice editing in prompts

**New**

- **Device templates.** Save a harness, model, reasoning effort and DSH run mode in Settings → Templates or from the CLI. Copy individual templates from another device and reuse them with `thread create --template`.
- `thread capabilities` and `thread modes` discover the target harness and its plugin modes. A requested run mode must be confirmed before the first task is sent.

**Changed**

- CLI-created threads, including detached threads, now start with full access. The `--approval-mode` flag was removed.

**Fixed**

- Voice keyboards could delete quotes, photos, files and earlier text or insert a phrase twice while revising a prompt. Returning from an attachment picker now preserves newer draft edits.

Update a device from Settings → Check/Update.
