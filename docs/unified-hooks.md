# Device hooks / automations

`pockymoe automation` (aliases `hooks`, `hook`), REST and the thread's
**Automations** button use one Rust Supervisor registry and SQLite execution
ledger. This works with Codex and ACP harnesses as well as Claude. Native Claude
watches stay a separate read-only projection: they are never imported or duplicated.
Recorded active/unconfirmed native watches block registering a Supervisor prompt
against that same session until a successful cancellation is recorded.

An automation belongs to its target thread. Its source can be every subsequent
complete turn of another local thread, a precise turn, lineage task or controlled
command. Only a registered
`prompt` action wakes a thread; results/reminders and command execution reports
always enter passive inbox, both when idle and during a turn. Reading an inbox
never starts execution. Existing queue/inbox/task/wake rules remain in force.

## CLI examples

Read `pockymoe skill` and use `thread status` / `POCKYMOE_THREAD_ID` for the
Pockymoe thread ID. The following create schedules only when explicitly run.
They require an existing local device connection and an open target thread.
Use disposable threads/workspaces when experimenting.

```sh
# Every hour, starting an hour after registration. Busy ticks merge into one pending.
pockymoe automation create --thread self --request-id hourly-check --json '{
  "name":"Hourly check",
  "trigger":{"kind":"interval","everySeconds":3600},
  "action":{"kind":"prompt","text":"Check the authorized project and report findings."}
}'

# One UTC/offset date. Choose a future date explicitly.
pockymoe hooks create --thread self --json '{
  "name":"One reminder",
  "trigger":{"kind":"at","at":"2030-01-01T12:00:00Z"},
  "action":{"kind":"notifyInbox","subject":"Reminder","text":"Review the report.","messageKind":"status"}
}'

# Weekdays at 09:30 Berlin time, DST-correct (5-field cron in an IANA zone).
pockymoe automation create --thread self --request-id standup --json '{
  "name":"Standup notes",
  "trigger":{"kind":"cron","expression":"30 9 * * MON-FRI","timeZone":"Europe/Berlin"},
  "action":{"kind":"prompt","text":"Summarise yesterday's commits for the standup."}
}'

# Listen to another local thread, without knowing its current or future turn IDs.
# Set SOURCE_THREAD_ID to its Pockymoe thread UUID first.
pockymoe hooks create --thread self --request-id source-thread-results --json "{
  \"name\":\"Other thread results\",
  \"trigger\":{\"kind\":\"threadEnded\",\"sourceThreadId\":\"$SOURCE_THREAD_ID\"},
  \"condition\":{\"kind\":\"statusIn\",\"values\":[\"completed\",\"failed\",\"interrupted\"]},
  \"action\":{\"kind\":\"notifyInbox\",\"subject\":\"Source thread ended\",\"text\":\"A complete source turn ended.\",\"includeClosingMessage\":true}
}"

# Full JSON files and typed predicate combinations use the same server validator.
# Fill SOURCE_THREAD_ID and TURN_ID from a real thread/turn before running this block.
cat > turn-hook.json <<EOF_JSON
{
  "name":"Build finished",
  "trigger":{"kind":"turnEnded","sourceThreadId":"$SOURCE_THREAD_ID","turnId":"$TURN_ID"},
  "condition":{"kind":"all","conditions":[
    {"kind":"statusIn","values":["completed"]},
    {"kind":"not","condition":{"kind":"statusIn","values":["interrupted","failed"]}}
  ]},
  "action":{"kind":"notifyInbox","subject":"Build result","text":"The selected turn finished.","includeClosingMessage":true}
}
EOF_JSON
pockymoe automation preview --thread self --file turn-hook.json
pockymoe automation create --thread self --file turn-hook.json --request-id build-reminder

# Successful lineage task #4: replace ROOT_ID with its root Pockymoe thread ID.
pockymoe automation create --thread self --json "{
  \"name\":\"Task result\",
  \"trigger\":{\"kind\":\"taskEnded\",\"rootThreadId\":\"$ROOT_ID\",\"taskNumber\":4},
  \"condition\":{\"kind\":\"statusIn\",\"values\":[\"completed\"]},
  \"action\":{\"kind\":\"notifyInbox\",\"subject\":\"Task complete\",\"text\":\"\",\"includeClosingMessage\":true}
}"
```

Immutable turn/task/command-ID subscriptions reject already ended sources with
`sourceAlreadyEnded`. Set `replayExisting: true` to explicitly run once immediately
instead. Register against the actual immutable turn ID, not "the next turn".
`commandKey` subscriptions match each new controlled wrapper execution of that key.

`threadEnded {sourceThreadId}` subscribes continuously to the source's complete
turns ending **after registration**, including a turn already running at registration.
Each turn produces at most one occurrence, for `completed`, `failed` or `interrupted`;
typed `statusIn` can filter these statuses. Tools/batches, idle state and closing or
deleting a thread do not produce completion occurrences. Registration never replays
history; `replayExisting: true` is rejected with `replayUnsupported` for this trigger.
At the next scheduler check, source closure/deletion pauses this subscription with
`sourceUnavailable`, removing its unexecuted actions. A closed source must reopen
before explicit resume; paused events are discarded, and reopening alone never
resumes the subscription.

```sh
# Register a script after this thread's controlled `focused-build` wrapper succeeds.
# This example uses fixed argv, explicit cwd and a bounded timeout.
cat > command-hook.json <<EOF_JSON
{
  "name":"After build",
  "trigger":{"kind":"commandEnded","sourceThreadId":"$POCKYMOE_THREAD_ID","commandKey":"focused-build"},
  "condition":{"kind":"exitCodeEquals","value":0},
  "action":{"kind":"runScript","argv":["/bin/sh","scripts/report-build.sh"],"cwd":".","timeoutSeconds":60}
}
EOF_JSON
pockymoe hooks create --file command-hook.json --request-id after-focused-build
# Run through the authenticated HTTP endpoint POST /api/threads/{id}/commands
# with {"commandKey":"focused-build","clientRequestId":"build-1","cwd":".","timeoutSeconds":120,"argv":["cargo","check","-p","pockymoe-runtime"]}.
# Inspect the result with GET /api/threads/{id}/commands/{commandId}.

# Time and precise completion events can execute scripts too; explicit shell is supported.
pockymoe automation create --json '{
  "name":"Hourly script",
  "trigger":{"kind":"interval","everySeconds":3600},
  "action":{"kind":"runScript","shell":"./scripts/check.sh > check-result.txt","cwd":".","timeoutSeconds":60}
}'

pockymoe automation list --thread self
pockymoe automation show --thread self AUTOMATION_ID
pockymoe automation runs --thread self AUTOMATION_ID --limit 20
pockymoe automation pause --thread self AUTOMATION_ID
pockymoe automation resume --thread self AUTOMATION_ID
pockymoe automation cancel --thread self AUTOMATION_ID
# Interval, at and cron hooks: one extra occurrence now; nextRunAt is unchanged.
pockymoe automation run --thread self AUTOMATION_ID --request-id run-1
pockymoe inbox list --kind result --kind status
```

`argv` and `shell` are mutually exclusive. On Unix shell uses `/bin/sh -c`; on
Windows it uses `cmd.exe /C`. Relative cwd resolves against the target workspace;
absolute cwd is accepted under existing device access permissions. These are
ordinary processes under the Supervisor's OS user, not a separate sandbox. No
new grants, script hashes or trust approval workflow is required.

Commands receive a cleared environment plus the non-secret process basics: PATH,
the command ID, HOME, USER, LOGNAME, SHELL, LANG/LANGUAGE/LC_*, TZ, TMPDIR, TERM
and XDG_* on Unix; SystemRoot, WINDIR, TEMP/TMP, USERPROFILE, HOMEDRIVE/HOMEPATH,
USERNAME, APPDATA/LOCALAPPDATA, PATHEXT and ComSpec on Windows. Connection tokens,
CLI config paths, managed credentials and upstream keys are not copied into
scripts, because any thread's agent can create a hook. A definition can add
variables with an explicit `env` object (at most 64 names of letters, digits and
`_`; the command ID names are reserved). `env` is stored in the plain hook
definition and shown with it, so pass a file path for a secret, not the secret. Stdout and stderr each retain
at most 64 KiB while draining the pipe; excess is discarded. Timeout is 1–300
seconds. The device allows at most four commands simultaneously. Unix timeout
kills the owned process group; Windows uses taskkill /T /F (Windows execution is
implemented but was not part of Linux validation).

A command runs independently of the request that started it: a dropped connection
only ends the wait, and `GET /api/threads/{id}/commands/{commandId}` (or retrying the same `clientRequestId`)
returns the saved outcome. Every accepted command reaches a terminal state. A
failure before spawn is `failed`; an executor error after spawn is `uncertain`.
When the Host process guardian cannot prove a command's processes stopped, the
command ends `uncertain` with `cleanupPending: true` and keeps its device slot.
The Supervisor rechecks such commands every 30 seconds, including after restart,
and releases the slot once the guardian proves they stopped.

## Definition and reliability

Triggers: `interval {everySeconds, anchorAt?}`, `at {at}`, `cron {expression,
timeZone}`, `threadEnded {sourceThreadId}`, `turnEnded
{sourceThreadId, turnId}`, `taskEnded {rootThreadId, taskNumber}`, `commandEnded
{sourceThreadId, commandId?, commandKey?}`. UTC interval anchors do not drift with
execution duration or DST. Dates require RFC3339 with an offset. A schedule runs on
the device that holds its target thread; there is no cross-device schedule or
arbitrary PTY command observer.

### Cron

`cron` computes `nextRunAt` from a cron expression in an IANA time zone
(`Europe/Berlin`, `America/New_York`, `UTC`); everything after that is the same
as for interval and at rules: the `nextRunAt` queue, `missedRunPolicy`,
`maxLatenessSeconds`, busy queueing and pause/resume.

- `expression` has exactly five fields, minute hour day-of-month month
  day-of-week, with numbers, `*`, lists (`1,15`), ranges (`MON-FRI`), steps
  (`*/15`, `9-17/2`) and English month and day names (`JAN`, `SUN`; 0 and 7 are
  Sunday). Aliases `@hourly`, `@daily`, `@weekly`, `@monthly`, `@yearly` and
  `@annually` are accepted. There is no seconds or year field, and no `L`, `W`,
  `#`, `?` or `@reboot`. When both day fields are restricted, either one matches
  (Vixie cron).
- `timeZone` is required. The Web form defaults it to the browser's zone.
- DST: a rule whose minute and hour fields are fixed values or lists (`30 2 * * *`,
  `0 9,17 * * *`) runs once at the first valid time after a skipped local time
  (02:30 on a spring-forward night runs at 03:00), and once when its local time
  happens twice (the first pass). A wildcard or stepped rule (`*/15 * * * *`,
  `0 * * * *`) keeps its real-time rhythm: nothing runs inside the gap and both
  passes of a repeated hour run.
- Creation, preview and resume reject an invalid expression with
  `invalidCron: …`, an unknown zone with `invalidTimeZone: …`, and an expression
  that never matches a date (`0 0 30 2 *`) with `invalidCron: … never matches`.
- Preview returns the next five run times; the device-wide list returns the next
  three. All times are UTC instants; show them in the rule's zone.
- After a downtime the latest missed occurrence runs once (`coalesceLatest`) and
  the others count into `missedCount` (capped at 10,000), or all are skipped
  (`skip`), unless `maxLatenessSeconds` has passed. The parser is the `croner`
  crate (MIT) with chrono-tz zone data compiled into the binary, so a device's
  system zone database does not matter.

### Run now

`POST …/automations/{automationId}/run` (body `{"clientRequestId":"…"}`,
optional; CLI `automation run`) adds one occurrence `manual:<id>` for an enabled
interval, at or cron rule and leaves `nextRunAt` alone. It follows the ledger: the
rule keeps at most one unexecuted occurrence, so with one already due or queued
the response returns that run with `alreadyPending: true`; a retried request ID
returns its original run. Event rules answer `manualRunUnsupported`, paused rules
`conflict`. A script action needs the device owner, as when creating it.

Typed conditions: `all/any {conditions}`, `not {condition}`, `statusIn {values}`,
`exitCodeEquals {value}`, `workspaceId {value}`, `commandId {value}`,
`replyLengthAtLeast {chars}`. The reply condition counts Unicode characters in
the closing reply's prose, excluding fenced and inline code; it is false without
a closing reply. Conditions
never run shell/JavaScript. Exit-code equality requires a known exit code and a
`completed` or `failed` status, so a normal nonzero exit can match its exact code;
unknown exits/timeouts never match. Condition nesting is capped
at eight levels. Script argv/output are available only with existing control access.

Trusted built-in plugins can declare `pluginAction {pluginId, action, input,
timeoutSeconds}` actions. The Supervisor validates the registered action, plugin
availability and enabled state before acceptance. Execution waits for an idle
target, uses an immutable settings snapshot, and records bounded output in the
same run ledger. Settings snapshots remain private. Plugin actions have a device
limit of four concurrent invocations and one per plugin, with a timeout of 1–300
seconds. Disable cancels pending invocations; accepted running invocations may
finish. Restart marks unfinished invocations `uncertain` without retrying them.
See [built-in plugins](builtin-plugins.md) for extension and manual-action APIs,
and [Content Quality](content-quality.md) for the reply and document editor.

Default `missedRunPolicy` is `coalesceLatest`, `maxLatenessSeconds` is 86400.
Optional `skip` skips accumulated missed ticks. Busy/downtime intervals advance
nextRunAt while preserving at most one unexecuted occurrence per schedule; merged
extra ticks increment missedCount. One running action may also have one pending
occurrence. Scripts wait for the target's entire turn and existing continuation
queue to finish. A queued prompt uses the normal whole-turn queue admission.

Events commit alongside turn/task/command terminal state. Event keys and occurrence
keys are unique. Action intent is saved in the run's immutable definition snapshot.
Inbox/continuation acceptance and the run receipt commit in one local transaction:
the run row is the local durable outbox. The database's existing exclusive process
ownership plus transactional state guards avoids multiple dispatchers; no network
lease or separate daemon is involved. Stable CLI request IDs return the original
receipt/execution; conflicting definitions are rejected. A command request is never
re-spawned when retried, even if the first request lost its response.

`queued` means accepted, not successful execution. Prompt admission binds
run → pendingSteerId → turnId atomically; turn terminal state records execution
completion. Script intent is durable before spawn and real wait records exit/output.
Restart changes starting/running commands without saved completion to `uncertain`
and emits a passive result. They never auto-retry. A child may continue after an
abrupt OS/process crash; inspect external effects and process state before deciding
to create a new execution. External side effects cannot be exactly-once guaranteed.

The scheduler checks four times a second, but an idle check is one indexed query.
Time rules wait in a `nextRunAt` queue and event rules wait until the event log
passes their cursor; only those rules are read. Closing or deleting any thread
wakes a sweep that pauses rules whose target or source became unavailable, with a
60-second fallback sweep.

Command and turn events carry automation ancestry; repeated automation IDs or
ancestry depth ≥3 are skipped. Script completions have no wrapper commandKey, so
ordinary named wrapper hooks cannot recursively match their own script executions.
No PTY/transcript text is interpreted as an executable event.

Pause/cancel atomically remove only this automation's unexecuted queue entries.
Running work is allowed to finish. Cancel is permanent; resume starts from future
ticks and discards paused events. Resume on an already enabled definition is a
no-op: retries preserve its event cursor, nextRunAt and anchor. The UI preserves
the create request ID across lost-response retries of the same definition and
target thread, clearing it after success. User Stop pauses that thread's prompt automations,
so they do not secretly wake it again. Closed/missing targets and deleted sources
pause schedules with a visible reason. Recovering threads defer actions and never
silently reconnect or reopen. Native historical imports do not generate script events.

Definitions, event journal and execution history are retained in the database;
editable definition revisions are future work. Create a replacement definition
explicitly when changing a hook. During background database maintenance,
cancelled automations whose target thread was deleted and that have remained
cancelled for at least 30 days (with no active runs) are purged along with
their `automation_runs` rows; cancelled rules whose thread still exists stay
for per-thread history and lifetime statistics.

## Schedules view

The Web **Schedules** view (`SchedulesContent`, `pages/SchedulesPage.tsx`) lists
every automation of the signed-in account: in relay mode across all of the
account's own devices (devices shared with you are left out: their schedules
belong to their owner), in local mode those of this device.

- Where it lives:
  - **Thread right dock** (`ThreadInspector.tsx`): inside any owned thread,
    Schedules shares the right dock with **Git**
    behind a single rail entry (**Thread panel**, which reopens the last-used of
    the three views, defaulting to Git, and closes when pressed again) and a
    three-way header view switch with icons, names, tooltips, `aria-pressed`,
    arrow/Home/End keys, and per-view `StatusMark` attention badges (the single
    rail entry aggregates them into one mark; phone layouts expose the same
    single entry in Thread tools / More sheet). In the thread dock,
    `SchedulesContent` opens **scoped to the current thread by default** (**This
    thread** vs **All devices** / **All threads** one-click switch, hiding
    redundant thread names and headings in thread scope and offering a one-click
    switch to all devices when the thread has none yet); **New schedule**
    preselects the current device and thread. At dock widths (360–900 px) the
    list switches between stacked three-line cards (< 740 px) and the four-column
    table (≥ 740 px) by container width, selection mode's action bar sticks to
    the dock's bottom, and `Esc` exits selection mode before closing the dock.
  - **Full account-wide page** (`/schedules`): stays reachable from the account
    menu (`RelayUserMenu`), from the desktop rail on pages without a thread dock
    (Thread map, Devices, Workspaces, `/schedules`, Account settings, Orgs,
    Projects — hidden on thread routes where the dock entry replaces it), from
    local mode's navigation menu (`AppShellNavigationMenu`), and via direct
    `/schedules` links.

- Data path: the browser asks each online device for `GET /api/automations`
  through the relay, like other per-device pages; the relay stores nothing about
  automations. Single-row pause, resume, live/closed cancel, run now, preview
  and create use the device's thread routes; cancelling a row whose thread was
  deleted and all bulk operations use the owner-only device routes
  `POST /api/automations/{cancel,pause,resume}` (with a translated update notice
  if an older Supervisor answers `404`). A device answers within 12 seconds or
  counts as failing for now; the page reads again every 30 seconds and on focus,
  and a background read that fails keeps the previous answer.
- Overview, filtering and error wording: a segmented filter shows counts by
  state (**All**, **Enabled**, **Paused**, **Needs attention** — paused with a
  reason, last run failed, or thread gone), omitting any zero-count segment
  other than **All**. When there are more than five schedules in total, a search
  field with a clear button filters by name, thread title, workspace label and
  trigger words. Known device error codes (`targetUnavailable`,
  `sourceUnavailable`, `userStop`, `invalidTrigger`, `pluginSettingsDisabled`,
  `pluginDisabled`, `pluginDisabledOrUnavailable`, `maxLateness`,
  `maxLatenessOrMissedRun`, `automationPaused`, `queueRemoved`) are rendered as
  translated text rather than raw codes.
- Orphaned rows and bulk actions: when a schedule's thread was deleted (or is
  closed and the rule is paused), its enable switch is disabled with an
  unavailable `ErrorMark` explaining why, while **Cancel schedule…** stays
  enabled and cancels via `POST /api/automations/cancel`. When any online device
  has schedules whose thread was deleted, a contextual bar below the toolbar
  offers **Cancel all…** directly; in the **Needs attention** filter it also
  offers one-click **Select all** so cleanup reaches confirmation in three
  clicks. Clicking **Select** in the toolbar (or long-pressing a live row on
  touch) enters selection mode with native checkboxes (`form-controls.css`),
  per-device and global select-all, `Shift+click` range selection,
  `Mod+click` toggling, `Esc` exit, and a sticky `role="toolbar"` action bar
  (**Pause**, **Resume**, **Cancel schedules…** with one shared confirmation
  listing counts and devices, **Exit selection**). Offline/cached rows cannot be
  selected; per-row successes clear while failures stay selected with an
  `ErrorMark` showing the reason.
- Sections and ordering: pinned rows appear first (in pin order), then one
  section per device (with device name, `DeviceStateMark` in relay mode, and
  count). Local mode has only one device and omits the redundant device heading.
  Within each device, enabled schedules sort by next run ascending, followed by
  paused, then unavailable.
- Rows and details: when the list container is wide enough (≥ 740 px) each list
  uses a four-column aligned grid (Name, Next run, Last run, Controls) with
  quiet column headings; below that container width (such as beside the desktop
  sidebar on narrower viewports, or on phones) each row falls back to a
  three-line card, with ≥ 40 px touch targets below 640 px. Name shows the title
  plus a single quiet second line of trigger words (always 24-hour, keeping
  rule and time zone whole; monospace expression when a cron rule cannot be
  worded), an ellipsized thread link (`workspace · title`, full text in `title`),
  and device name when pinned across multiple devices. Next run shows the relative time updated by the
  shared visible clock above the absolute time in the rule's zone (with the
  following two runs in the tooltip), or `ScheduleStateMark` when paused /
  unavailable. Last run shows a status mark and relative time, a failed run in
  danger colour with `ErrorMark`, and inline "Requested…" feedback after **Run
  now** until the next refresh. Controls stay always visible (enable switch with
  optimistic pause/resume and `ErrorMark` on failure/unavailability, pin toggle,
  and `ManagedObjectMenu` ⋯ / right-click / long-press with **Run now**, **Open
  thread**, **View details**, **Duplicate as new schedule**, **Pin/Unpin**, and
  **Cancel schedule…**). Activating a row expands in-place accordion details (one
  open at a time): the action text in a quoted block with `CopyButton`, the full
  rule and zone, the next three runs, the last five runs from `…/runs?limit=5`
  (reusing the per-thread run-history list), created date, and optional lifetime
  run/action counts.
- An offline, failing or too old device keeps its own section saying so. When
  this browser saw its list before, those rows are shown greyed with the time
  they were seen and cannot be acted on; they still expand to show only what the
  cache holds (names, triggers and states — never prompt or script text). First
  load shows skeleton rows; an empty account shows a centred prompt with **New
  schedule**; an empty filter/search offers **Clear filters**.
- Pins put rows first, in pin order, across devices. They are
  `pinnedSchedules` in `/relay/account/preferences` (`{deviceId,
  automationId}`), so they follow the account to every browser; in local mode
  or with a relay too old to store them they stay in this browser, noted on the
  Pinned heading's quiet info mark. Cancelling unpins; a pin whose automation
  its device no longer lists (cancelled elsewhere) is dropped. A pinned row of
  an unreachable device without a cached copy stays as a placeholder that can be
  unpinned.
- **New schedule** (and **Duplicate as new schedule**, the stand-in for editing
  since there is no update endpoint) opens a two-column window on desktop and a
  single column sheet on phones, with a fixed title and actions footer while the
  middle body scrolls (including above the phone keyboard-safe area). The form flows **What** (wake the thread with a
  prompt, or an inbox notice) → **Where** (device when there is more than one;
  open threads labelled `workspace · title`, most recently active first, with a
  filter field when there are more than eight threads) → **When** (**Daily**
  defaulting to 09:00 with a weekdays-only checkbox, **Weekly** multi-select
  weekday chips + time, **Interval** every N minutes/hours/days, **Once** at a
  local date and time, or **Cron**, with a compact time-zone picker defaulting
  to the browser's under Daily/Weekly/Cron) → optional **Name** → **Pin after
  creating**. The right summary panel (below the form and above the action
  buttons on phones) updates live with a one-sentence summary and the device's
  preview of the next five runs (relative and absolute times) or why the rule is
  invalid. Creation uses the thread's create API with a request ID kept across
  retries of the same definition. Closing a changed form asks first.

## HTTP

All public DTO fields are camelCase. Existing device/relay control permissions apply.

```text
GET      /api/automations?includeCancelled=false     (device owner only)
POST     /api/automations/cancel                     (device owner only, max 200 ids)
POST     /api/automations/pause                      (device owner only, max 200 ids)
POST     /api/automations/resume                     (device owner only, max 200 ids)
GET/POST /api/threads/{threadId}/automations
POST     /api/threads/{threadId}/automations/preview
GET      /api/threads/{threadId}/automations/{automationId}
POST     /api/threads/{threadId}/automations/{automationId}/pause|resume|cancel|run
GET      /api/threads/{threadId}/automations/{automationId}/runs?limit=20
POST     /api/threads/{threadId}/commands
GET      /api/threads/{threadId}/commands/{commandId}
```

`GET /api/automations` lists every automation on the device, newest first and
without cancelled ones unless `includeCancelled=true`. Each item is the thread
list's item plus `thread` (`id`, `title`, `workspaceId`, `workspaceLabel`,
`closed`; null when the thread was deleted), `lastRun` (the latest run or null) and
`upcomingRuns` (the next three times of an enabled time rule). It is owner only,
like `/api/thread-activity`: a share or grant never sees other threads' rules.

`POST /api/automations/{cancel,pause,resume}` takes `{"ids": ["…"]}` (at most
200 IDs) and returns `{"results": [{"id", "status", "errorCode"?, "error"?}]}`
for each requested ID in order. `cancel` commits in one transaction regardless
of whether each automation's thread is live, closed or deleted (`cancelled`,
`alreadyCancelled`, `notFound`). `pause` pauses enabled rules in one
transaction while preserving existing pause reasons on already-paused rules
(`paused`, `alreadyPaused`, `alreadyCancelled`, `notFound`). `resume` validates
each paused rule and refuses deleted/closed threads or invalid rules per ID
(`resumed`, `alreadyEnabled`, `refused`, `alreadyCancelled`, `notFound`). All
three are owner only (`grants::owner_only`).

Create body: `{ "definition": { ... }, "clientRequestId": "stable-key" }`.
Preview body: the definition directly. Command body: `{ "argv": ["..."],
"cwd": ".", "timeoutSeconds": 60, "commandKey": "build",
"clientRequestId": "build-1" }`. CLI operations use existing `/api/cli` and call
these same runtime services. Read-only shares can inspect definitions/history;
control is required to create/control hooks or access command execution/output.

For example, POST to `/api/threads/TARGET_A/automations` to monitor source B:

```json
{
  "clientRequestId": "listen-b-v1",
  "definition": {
    "name": "Source B completed turns",
    "trigger": { "kind": "threadEnded", "sourceThreadId": "SOURCE_B" },
    "condition": { "kind": "statusIn", "values": ["completed"] },
    "action": {
      "kind": "notifyInbox",
      "subject": "Source B result",
      "text": "A complete source turn ended.",
      "includeClosingMessage": true
    }
  }
}
```

Replace TARGET_A/SOURCE_B with actual local Pockymoe thread IDs. The target
is selected by the URL; no turnId is required. The same trigger supports explicit
prompt or runScript actions through the existing action and busy-turn rules.

Web changes require the independent shared UI commit; the public Web picks it up
when `thread-ui.sha` on `main` is set to that full SHA, which deploys GitHub Pages.
A device Supervisor restart alone does not publish UI.
