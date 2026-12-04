Codex context details work with current Codex versions again; Notifications arrive from devices whose clock is off; The DeepSeek Harness switch leaves every conversation's plugin list; Leftover diagnostic files are cleaned up and Claude usage survives format changes; An idle device no longer burns CPU on queues that cannot start; Open pages no longer keep every device busy; A busy relay answers faster; Idle devices use far less relay bandwidth.

**New**

- A device's page shows **Clock off by 5 minutes** when its clock differs from the relay's by more than a minute. Tap it to see whether the clock is ahead or behind and how to fix it. Relay admins see the same in a device's details.

**Changed**

- In a device's details in the relay admin console, **Last heartbeat** is now **Last seen**: the last time the relay heard from the device in any way.
- The iOS Live Activity has been removed. The relay no longer sends Live Activity updates; native and browser notifications are unchanged.
- **No DeepSeek Harness plugin.** Settings > Plugins and each conversation's plugin list no longer show a DeepSeek Harness switch; it did nothing outside DeepSeek Harness conversations. Every DeepSeek Harness conversation keeps its DeepSeek Harness panel, `/harness` and the embedded console. The panel button depends only on the conversation it belongs to, also in split view.
- The relay connection backs off when it keeps dropping right after connecting, and retries a rejected device token at most once a minute.
- **Less background work on an idle device.** Queued messages, wakes, questions and schedules now start when something happens instead of being looked for four times a second, so an idle Supervisor reads its database a few times a second instead of dozens. Claude threads nobody has opened for half an hour are no longer watched for scheduled turns until they are opened again; what finished meanwhile appears then.
- **Less idle load on devices.** Whether a device is online now comes from the relay's own view of its connection, so open pages no longer ask every device every few seconds. A device is checked directly when you go to it, open its page, retry it on the map or refresh the Devices page. A sleeping device shows as offline within 15 seconds.
- Device cards on the Devices overview update their CPU and memory reading once a minute and only while they are on screen; a device's own page and the open monitor stay live. The sidebar reading pauses while the sidebar is collapsed.
- In a browser, live updates of conversation states follow the devices you are working on (the open conversation, open tabs, the map, a device's page); other devices' lists refresh every minute.
- **The relay no longer queues every check behind one database connection.** Access checks for browser connections and device requests are remembered until a share, grant, session, account, device or organization change makes them stale, and other reads use their own read-only connections, so one slow request no longer holds up every device and browser. Revoking access still takes effect on the next message or request. Self-hosted relays can set `POCKYMOE_RELAY_READ_CONNECTIONS` (4 by default).
- **Less relay traffic.** A device now tells the relay only what changed (a new conversation, a turn starting or ending, a port mapping) instead of repeating its whole conversation list every 3 seconds. An idle device with a few hundred conversations sent about 1 GB a day that way; it now sends a few megabytes. Update the relay before your devices, as usual.

**Fixed**

- **Context details for current Codex.** With detailed context inspection on, Codex 0.172 and later showed no breakdown in the context panel, and each open conversation's private trace kept growing on disk (17 MB in 90 minutes). The Supervisor now reads Codex's new trace format, deletes each part of it once read, and removes trace folders that a Codex process which already ended left behind.
- **Notifications from a device whose clock is off.** The relay refused the notifications of a device whose clock ran more than a minute ahead, and the device kept sending them again for a day; a device whose clock ran behind could skip browsers that had just turned notifications on. The relay now works out how far each device's clock is off and corrects the times it reports.
- Context Inspection trace folders left behind by a Supervisor that was killed or crashed, or by an earlier version, are deleted when the Supervisor starts. A device that collected tens of thousands of them gets the space back.
- Deleting a workspace now also deletes its threads' context step records, and records of threads that no longer exist are removed by the hourly maintenance.
- The daily disk cleanup removes the update folders the retired npm launcher left in `updates/` (about 12 MB each).
- If Claude Code changes the format of its session files, native Claude turns are still counted, from Claude's live output, instead of showing no tokens or cost.
- Commit and pull request text written by Claude no longer leaves an empty folder in `~/.claude/projects` on every use.
- **Less CPU while harnesses wait.** Every loaded harness was checked for an exit ten times a second, and with Context Inspection on, a running Codex prompt read its trace folder forty times a second, also while it waited for an approval or a plan review. A harness exit is now noticed when it happens without checking, and the Codex trace is read when Codex reports token usage, with a fallback that slows to once every 2 seconds while nothing changes.
- **Idle CPU.** A queued message whose session or harness was gone was retried every 5 seconds indefinitely, starting a harness each time and leaving a file behind on every attempt; after weeks this kept a CPU core busy on an idle device. Failed starts now back off (5 seconds, doubling up to 15 minutes) and stop after 12 attempts, and the thread shows as stalled. Sending another message tries again.
- Process records and Context Inspection trace folders are removed when their process ends, instead of accumulating (hundreds of thousands of files on a long-running device).

**Known limits**

- Codex stops writing its trace after 256 MB in one process, about a day of steady work; the context details of that conversation then stop updating until its Codex process starts again.
- A conversation imported, forked or deleted without a turn reaches the people you share its workspace with within a minute.

Update a device from Settings → Check/Update.
