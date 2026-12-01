Summary: Fix DeepSeek Harness 0.2.1+ bridge regression and report unavailable controls clearly
Fixed: DeepSeek Harness 0.2.1+ sessions now pass the owner Peer required by DSH's
  gateway and adapt to DSH 0.2.2's subagent tree API (`subagents.rootOf`), restoring
  session startup, plugin toggles, bundles, model providers, permission presets and
  plugin commands (such as `/purge`) across 0.2.0 – 0.2.2.
Changed: Failed DSH bridge calls no longer fail silently: the DeepSeek Harness panel
  explains which section is unavailable with the raw DSH error in its detail bubble
  and a retry button, warns when the installed DSH version is newer than the bridge's
  tested range, and logs each distinct failure once per session in the Supervisor.
