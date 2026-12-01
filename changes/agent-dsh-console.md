Summary: Align DeepSeek Harness with the web profile and embed its console in Pockymoe
New: **Embedded DeepSeek Harness console.** Owners can open DSH's own Web console
  directly inside Pockymoe from the DSH thread panel, `/harness`, and Settings →
  Harnesses → DeepSeek Harness (desktop dock/modal and full-screen phone sheet with
  a clear Back/Close button), both locally and over Relay. DSH's session cookie stays
  strictly device-side inside the bridge proxy and never reaches the browser or URLs,
  and non-owners (shares, members, guests) are refused.
Changed: DeepSeek Harness now starts with `--profile web --patch <dsh-acp-app>` so
  plugins installed for DSH's own app (such as `dsh-purge-community` and
  `@liustack/modlens`) load natively and console settings (including the first-run
  preview notice) save cleanly without locking. Existing `acp`-profile threads keep
  working, and missing Pockymoe-managed routes from `profiles/acp/cordis.patch.yml`
  are copied non-destructively into `profiles/web/cordis.patch.yml` (with backup)
  without overwriting user settings. When the embedded console is available, the
  redundant flat Profile settings, Plugins, Bundles and Model providers lists are
  hidden from the Pockymoe DSH panel (retained in plain-ACP fallback).
Fixed: Opening the DeepSeek Harness bottom panel no longer lets the empty terminal
  placeholder show through behind it.
