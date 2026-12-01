DSH plugins and their settings open inside Pockymoe through DSH's own console, DSH works again on 0.2.1 and later, and Antigravity threads can be forked.

**New**

- **Embedded DeepSeek Harness console.** Owners can open DSH's own Web console directly inside Pockymoe from the DSH thread panel, `/harness`, and Settings → Harnesses → DeepSeek Harness (desktop dock/modal and full-screen phone sheet with a clear Back/Close button), both locally and over Relay. DSH's session cookie stays strictly device-side inside the bridge proxy and never reaches the browser or URLs, and non-owners (shares, members, guests) are refused.
- **Antigravity thread forks.** Antigravity (`agy` 1.5.15+) threads now enable both whole-thread `/fork` and the turn-row fork button, cloning the conversation's SQLite store (and truncating history to the chosen turn) without interrupting the running source session. Older `agy` versions keep fork disabled with an explicit version requirement.

**Changed**

- DeepSeek Harness now starts with `--profile web --patch <dsh-acp-app>` so plugins installed for DSH's own app (such as `dsh-purge-community` and `@liustack/modlens`) load natively and console settings (including the first-run preview notice) save cleanly without locking. Existing `acp`-profile threads keep working, and missing Pockymoe-managed routes from `profiles/acp/cordis.patch.yml` are copied non-destructively into `profiles/web/cordis.patch.yml` (with backup) without overwriting user settings. When the embedded console is available, the redundant flat Profile settings, Plugins, Bundles and Model providers lists are hidden from the Pockymoe DSH panel (retained in plain-ACP fallback).
- Failed DSH bridge calls no longer fail silently: the DeepSeek Harness panel explains which section is unavailable with the raw DSH error in its detail bubble and a retry button, warns when the installed DSH version is newer than the bridge's tested range, and logs each distinct failure once per session in the Supervisor.

**Fixed**

- Opening the DeepSeek Harness bottom panel no longer lets the empty terminal placeholder show through behind it.
- DeepSeek Harness 0.2.1+ sessions now pass the owner Peer required by DSH's gateway and adapt to DSH 0.2.2's subagent tree API (`subagents.rootOf`), restoring session startup, plugin toggles, bundles, model providers, permission presets and plugin commands (such as `/purge`) across 0.2.0 – 0.2.2.

Update a device from Settings → Check/Update.
