# Web live updates and request budget

An open thread page learns about changes from the Supervisor WebSocket (`/ws`,
or `/relay/devices/<id>/ws` through a relay). HTTP reads follow the events that
announce a change; timers are only a slow fallback, and nothing is polled while
the tab is hidden. Requests a hidden tab would have made run when it is visible
again. `e2e/network-budget.spec.ts` counts the requests of an open thread while
idle, while a turn runs and while hidden, and fails when a change exceeds them.

## What refreshes what

| Data | Refreshed by | Fallback |
| --- | --- | --- |
| Thread summary (`/api/threads/<id>?view=summary`) | Current-thread `thread.turn.started`, `thread.updated`, goal and request events; a reconnected socket; a return to the tab while a turn runs; a turn end without a following `thread.updated` (older Supervisors). Silent refreshes are single-flight with one trailing follow-up so bursts faster than relay RTT never discard an in-flight read | Every 3 s while a turn runs and no socket is open |
| Working turn's operations (`/api/threads/<id>/turns/<turnId>/detail`) | Once fresh summary lands and the turn shows open (long running turns request `?tail=30` up front, loading earlier steps on demand); again when a summary reports more deferred operations (`deferredItemCount`) than that detail and the live item events hold | none |
| Thread list (`/api/threads?includeAgentThreads=true`) | Other threads' `thread.turn.*` and `thread.updated` events, at most every 2 s; a reconnect | 60 s (10 s while the socket is down) |
| Capability snapshot (`/api/threads/<id>/capabilities`) | Current-thread turn, `thread.updated`, `thread.harness.ready` and collaboration events; 1.5 s and 6 s after the thread connects while the page is open, because ACP agents announce commands after a session opens; a reconnect | 60 s |
| `/healthz` | Every 2 s, only while the socket is not open | none |
| Device metrics (`/api/device/metrics`) | Opening the monitor dialog; the readout coming into view after a full interval | 15 s for the topbar and sidebar readout and a device's own page, 60 s for a card on the Devices overview, only while the readout is on screen (not scrolled away, not in a collapsed sidebar); 5 s while the dialog is open |
| Harness processes (`/api/device/processes`) | Expanding the monitor's memory row; `thread.runtime.loaded` / `thread.runtime.released` events | 3 s while the row is expanded |
| Thread Git context, status, diff and commits | Opening the Git panel; the thread's `updatedAt` changes; returning to the visible tab; manual refresh. Reads run only while the panel and tab are visible | none |

The page loads the summary once on open. The first socket open re-reads it only
when the thread is running, since a running turn's events may predate the
subscription. A failed first load retries with backoff (3 s doubling to 60 s).
The agent status, models and capability bundle loads once per provider.

Opening a thread from the map, sidebar, tabs, activity list, notifications,
device page, search or phone sheets starts its initial summary fetch
(`?view=summary&limit=3`) immediately and shows one-frame opening feedback on
the clicked item plus a thin top progress bar. Route commit is bounded to 200 ms
(`THREAD_OPEN_COMMIT_BOUND_MS`): cached threads switch synchronously while
visibly marked as refreshing (`ThreadRefreshingBanner`) until fresh detail
arrives, and the quiet/stall indicator (`"N min without new output"`) waits for
fresh detail or live events rather than computing from stale cache. Fast uncached
loads (< 200 ms) keep the previous view painted to avoid a blank flash, and
slower loads commit at 200 ms into a non-blank loading skeleton backed by the
thread index with a disabled composer. Duplicate clicks on the same opening
thread are ignored; clicking another thread supersedes the pending open so stale
responses cannot steal the route, and failures before or after commit surface
the ordinary retryable error state. Auto-resuming an unloaded or recovering
harness runs in parallel with detail reads rather than blocking or discarding
them, mutation guards are scoped per route so a slow mutation on one thread never
stalls another route, and incoming detail snapshots merge monotonically by
freshness so a slower or older response cannot overwrite newer content.

Per-thread reading state is kept keyed by `device + threadId` across desktop top
tabs, the phone thread switcher, list/map opens, split panes and page reloads
(`sessionStorage`, cleared on sign-out or account switch). The bounded LRU pins
currently open tabs alongside the last 20 recently opened threads in both the
reading-state store and the thread detail cache. Earlier pages loaded on demand
are preserved in `recentThreadDetails` across background `?limit=3` refreshes
and tab switches; on a cold cache (such as after reload), the timeline
automatically loads earlier pages until the saved anchor turn arrives (or falls
back to the nearest loaded turn). Scroll position is anchored to the topmost
visible message, log row or turn plus its pixel offset inside that element—not a
raw pixel offset—and is restored before paint without jumping to the bottom
first. Reader-toggled `"Show more"` message bodies, turn work lines, narration
runs/stretches, changed files, reasoning panels and individual tool/command rows
stay as left; untouched turns and items keep automatic expansion rules (working
turns open, finished turns fold, command output never auto-opens). Returning to
a thread left at the bottom continues following new output; returning to a
scrolled-up thread holds the anchor and shows the `"Latest"` jump control until
the reader scrolls to the bottom, clicks `"Latest"`, sends a prompt or follows a
search deep link.

The thread list is the single source for the page, its workspace tabs and the
workbench navigation. It starts alongside the open thread. The sidebar shows
the most recent list while it refreshes and waits for a complete list before
showing a new count. Neither model discovery nor a harness capability check
holds up the list. The Supervisor looks up live turns and reconciles stale
running rows in the same SQL statement. Health checks read just the IDs of
running threads, respecting the same visibility rules. In relay mode the navigation reuses it for the current
device, and re-reads other devices' lists every 30 s and on return to the tab.
A device it cannot reach (offline, timing out, or refusing this browser) is
skipped for 30 s, doubling to 10 min, and its threads show as unknown meanwhile.
A closed split does not keep polling its reference thread, and subscription usage
is not polled while the tab is hidden.

Thread renames and deletions made elsewhere emit no event; they appear on the
list fallback or on return to the tab. A rename in this browser updates locally.
An open desktop tab, or a local-mode recent, whose thread the device's list no
longer names is read once (`?view=summary&limit=1`, at most every 5 min each,
never the open tab); a `thread not found` answer removes it.

Socket pings run every 2 s while visible; an unanswered foreground probe gets
30 s before the socket is replaced. The account index (below) pings its sockets
every 15 s and replaces one after 45 s without an answer. Returning from a hidden or suspended tab
first sends a fresh probe instead of rejecting the connection for an old pong.
Close/error events from an already replaced socket cannot restart the new one.
The topbar reserves a fixed connection-status slot even when healthy status is
hidden, so connecting/offline/security indicators never shift the other buttons.

Thread events carry no sequence and are not replayed, so the page recovers a
gap by reading again. A socket that closes does that when it reopens. A
suspended tab's socket can stop delivering without closing; returning to the tab
while a turn runs therefore reads the summary even when the socket looks open.
The summary leaves a working turn's operations out, so the shared timeline
compares its `deferredItemCount` with the operations it holds (the turn detail it
loaded plus live item events) and reads the turn detail again when the summary
reports more, at most once per reported count; a failed read retries the same
way. The Supervisor closes a socket whose subscription falls behind the event
bus instead of skipping the events it missed, and the Relay passes that close to
the browser.

The page also tells its socket which threads it displays, so the Supervisor
keeps their harnesses loaded: `{"type":"thread.view","threadIds":[...]}` with the
full set, sent when the set changes, when a socket opens, and when the tab
becomes visible again. The set is the primary thread plus a split pane showing a
conversation; a split on another device reports on that device's socket. The
split's files and collaboration views, hidden panes and view-only shares do not
count, and the split reads capabilities with `?load=false` so it never starts a
harness. A tab hidden for 60 s sends an empty set.

The Relay accepts `thread.view` as a connection control message, alongside
`supervisor.ping`, including on read-only connections. The device still checks
each reported thread's control permission before retaining its harness. A viewer
report must not close the socket: HTTP chat requests can succeed even while a
rejected report makes the separate realtime connection repeatedly reconnect.

## Device presence and account-wide reads

Whether a device is online is the relay's cached view of its tunnel: connected,
with a frame (the device's 3-second ping included) received within 15 s.
`/relay/portal`, `/relay/devices` and `/relay/devices/<id>/presence` answer from
it without reaching the device, so reading presence costs the device nothing. A
real check (`presence?probe=1`, one `/healthz`) runs only when the reader goes to
a device: the address names it (its workspaces, threads or a thread on it), its
own Devices page opens, the map's Retry, or the Devices page's refresh. The relay
shares a check among concurrent callers and runs at most one per device every
10 s; a failed check keeps the device offline in the cached view for 60 s, or
until a later check succeeds or it reconnects
([details](auth-and-connectivity-modes.md#relay)).

The account index (sidebar, activity, map, Devices; one per signed-in shell)
reads:

| Data | Refreshed by | Fallback |
| --- | --- | --- |
| Portal (devices, presence, shares) | Opening; return to the tab | 30 s while visible |
| Each online owned device's workspaces and threads | Index events on a live socket, at most every 2 s; a socket that opens. A read replaces a row unless an event changed it after the read began; an event older than its row reads the list | 60 s |
| Map activity, today's cost, metrics and Supervisor version | Opening the map; a turn ending | 60 s while the map shows |

The thread map displays the device list as soon as the portal answers. Cached
rows, a pending list, a failed read and an offline device have separate states.
Each device can be retried independently. Thread lists and workspace names are
requested in parallel. Threads with unknown workspace names wait up to one
second for labels. Cached names can be used immediately. Activity and cost
can arrive later without delaying navigation. The standalone map refreshes
every 30 seconds while visible.

A device's rows show as soon as its list is read (`listedDeviceIds`). Thread
summaries follow, six at a time, and the device then counts as read for native
notifications (`syncedDeviceIds`). A device that says it runs 0.14.55 or later
(one `/healthz` per connection) names pending requests in its list, so only
threads whose request the index lacks, lost backends and recently ended turns
without a turn id are read. An older device, or one that does not say, is asked
about every open thread whose revision is new, and about its running threads
again every minute, since its list cannot say what waits.

In a browser the index keeps an event socket only for the devices the page shows:
the one the address names, the devices of open tabs, a device's own Devices page,
and every online device while the map or the Devices overview shows. A socket no page needs closes after
30 s; the other devices follow the 60 s list refresh. The desktop and mobile
hosts keep a socket for every online device, since their badge and activity
cover the whole account.

The Devices page reads each online device's statistics and `/healthz` (its
latency and version) once, then every 60 s and after a turn ends; on a device's
own page only that device. Its account sharing checks read the portal every 30 s
while the page is visible. The sharing lists (the Sharing tab, a device's Access
and Settings tabs) read the portal every 3 s while visible; the window-only
instance the device list keeps for `?shareDevice=` reads it once and on a
sharing change.

## First-paint bundle

`apps/supervisor-web/vite.config.ts` groups vendor packages into chunks but
leaves the shared UI (`@pockymoe/thread-ui`) and all stylesheets to Rollup's
default chunking. The shared UI's lazy imports (Monaco editor and diff, the
workspace panel with the graph view, xterm, Mermaid) therefore stay separate
chunks loaded on use. Assigning the shared UI, or a stylesheet such as
`xterm.css`, to a manual chunk turns that chunk into a static dependency of the
entry and puts it back into first paint. `lucide-react` resolves to its ES module
build so unused icons are tree-shaken.
