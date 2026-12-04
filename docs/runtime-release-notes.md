Slack bug reports reach Pockymoe and agents can file them in Plane

**New**

- **Their own sign-ins on a shared device.** When you share a whole device or a workspace as a Collaborator who can create new threads, tick **Their own sign-ins**: their conversations then use their own Codex, Claude, GitHub and git identity and SSH key instead of yours. **Review device grant** says it before you sign. It needs a device protected with your account key and updated to this release.
- **My setup.** Someone you gave their own sign-ins opens **My setup** from the share under **Sharing**: they sign in to their harnesses and GitHub CLI, set their git identity, paste a GitHub token, generate or import an SSH key, and can delete their setup.
- **Personal setups** in a device's **Access** tab list who has their own setup there, whether it is active, when it was used and roughly what is set up, with **Delete setup…**.
- A conversation that runs with someone's own sign-ins says whose in its header. When you prompt such a conversation as the owner, a line above the message box says it runs on their sign-ins; when their access ends it becomes read-only.
- When a device owner declines your access to a project, your inbox tells you ("alice did not approve you using laptop through project Web").
- Project cards on an organization's Projects tab show how many devices are attached.
- **Slack bug triage.** With the Plane-Slack bridge, the Plane plugin delivers Slack bug reports to a thread: rules can take the new **Slack report** event and match channels and triggers. `pockymoe guide slack-triage` sets up a triage thread that runs every 30 minutes.
- **Agents can create Plane work items.** `pockymoe plane create` and `pockymoe plane comment` use the plugin's Plane connection once the owner turns on **Let agents create Plane work items** (off by default). `--slack-ref` links the work item to the Slack message, and the bridge answers there.

**Changed**

- **Joining as admin takes one step.** An invitation to join an organization as an admin now says so before you accept ("invited you to join Acme as an admin"); once an admin approves, you are an admin, with no second invitation to accept. Making an existing member an admin still asks them first.

**Known limits**

- A personal setup is not a security boundary. Everyone's agents run as the same user on the device and can read each other's sign-in files, yours included: give it only to someone you would trust with your own sign-ins.
- Conversations with someone's own sign-ins run on Linux devices only. Gemini, Cursor and Copilot cannot be signed in to a personal setup; Cursor and Copilot are not offered to such a person.
- When the person's account key changes, their setup stays disabled until you delete it.
- At most 20 work items and 60 comments an hour per device.

Update a device from Settings → Check/Update.
