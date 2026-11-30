Plane becomes a built-in plugin that sends matching Plane work items to your threads.

**New**

- **Plane plugin.** Settings → Plugins → Plane watches a Plane workspace and sends work items that match your rules to a thread, as inbox mail or a queued task. It reads Plane's REST API with an API key, so it works with any Plane, or the Plane–Slack bridge feed. Rules match on event, project, labels, priority, state, people and text; Try rules shows what a rule would send without sending it. Work item text reaches the agent only inside a marked data block, never as instructions. See docs/plane.md.
- **Plane connections.** Settings → Connections has Plane API and Plane bridge feed connections; their keys stay on the device and are never offered to an agent.
- **Import from the Plane issue push plugin.** If the external `matterlab.plane-issues` plugin is installed, the Plane settings offer to import its rules, token and position, then turn it off. Work items it already sent are not sent again.

**Fixed**

- The VS Code plugin settings show the openvscode-server version again, and removing it asks the right question.

Update a device from Settings → Check/Update.
