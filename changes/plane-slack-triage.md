Summary: Slack bug reports become Plane work items
New: **Slack bug triage.** With the Plane-Slack bridge, the Plane plugin delivers
  Slack bug reports to a thread: rules can take the new **Slack report** event and
  match channels and triggers. `pockymoe guide slack-triage` sets up a triage thread
  that runs every 30 minutes.
New: **Agents can create Plane work items.** `pockymoe plane create` and
  `pockymoe plane comment` use the plugin's Plane connection once the owner turns on
  **Let agents create Plane work items** (off by default). `--slack-ref` links the
  work item to the Slack message, and the bridge answers there.
Known limits: At most 20 work items and 60 comments an hour per device.
