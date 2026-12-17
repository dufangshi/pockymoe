# Device turn statistics

`GET /api/stats/summary?range=1h|24h|7d|30d|all|today|custom&tz=<timezone>&origin=<origin>[&start=<rfc3339>&end=<rfc3339>]`
reports this Supervisor's **persisted** execution ledger. It is available through
normal encrypted relay device transport, to the owner only. Shared grants and
Treer thread-scoped viewers cannot read device-wide totals. Health advertises
`capabilities.statsSummary: true`; clients must also handle older devices' 404/400
responses and missing additive fields. When omitted, HTTP defaults remain `today`,
`UTC`, `all` origins for backwards compatibility; the Web UI defaults to rolling
`24h` (and remembers the browser's choice, falling back older devices that return
400 for rolling/custom ranges to their nearest calendar range with a note).
Invalid range, timezone, origin, or custom bounds return 400.

## Turns and initiating origin

A turn is one admitted harness execution in one thread. It is not an API request,
a chat message, a tool call, a steering message or a subscription allowance unit.
A tool-heavy turn can contain many model requests. All origins count by default:

| Origin | Authoritative evidence at admission |
| --- | --- |
| `owner` | Local/device-owner prompt or goal, with no verified non-owner sender |
| `guest` | Verified share recipient recorded on the accepted prompt or goal |
| `agent` | Parent/delegate or peer message, or an explicit Supervisor delegate wake |
| `automation` | Automation run bound to the queued prompt, or an explicitly scheduled native Claude turn recovered from its transcript |
| `unknown` | Pre-migration rows and imported executions without trustworthy initiating identity |

`origin` is the initiator of the execution. Steering by another source does not
change the already-running turn's origin. Queue acceptance alone is not a turn;
a cancelled pending prompt and a command-only hook create no turn. A delegate
execution is counted in its own thread; it is not also a parent execution.
Resume/connect/recovery observes or continues the same turn ID, and adds no turn
unless a new prompt actually starts another execution. Interruptions and confirmed
failures count; `recovering` means completion is unconfirmed, not success/failure.

Migration 21 adds `thread_turns.origin` with default `unknown`. It **does not guess
old origins** from prompt text, titles, thread lineage or current ownership.
Per-turn responses expose `origin`; older devices may omit it. The query's origin
filter applies to totals, daily/hourly, models, workspaces, longest threads and
origin groups. Device-wide `activeThreads` and `runningTurns` are current counts
and remain independent of the historical range/origin filter.

Forked history is context, not a fresh execution. New fork copies retain source
IDs in `history_copy_of`; summary and activity exclude those copies while the
conversation still displays them. Old unmarked copies cannot be distinguished
safely and are not guessed away. A subsequent execution in a fork counts normally.

## Time, counts and duration

Timezone accepts an IANA name or integer minutes **east of UTC**, -840 to 840
(the inverse of JavaScript `Date.getTimezoneOffset()`).

### Rolling windows and bucket alignment

Rolling presets (`1h`, `24h`, `7d`, `30d`) end at `now` and align buckets to
round boundaries in the requested timezone, with **only the last bucket partial**
(`partial: true`, `end` clamped to `now`) whenever `now` is not on an exact
bucket boundary (when `now` lands on an exact boundary, the final completed bucket
ends at `now` and `partial` is omitted):

| `range` | Window kind | `seriesGranularity` | Buckets | Alignment & DST behavior |
| --- | --- | --- | --- | --- |
| `1h` | `rolling` | `5m` | 12 | Local 5-minute boundaries (`:00`, `:05`, …), UTC RFC 3339 keys |
| `24h` | `rolling` | `hour` | 24 | Local clock hours (`:00`), UTC RFC 3339 keys; fall-back repeated hours keep two distinct chronological buckets; spring-forward skips the nonexistent hour |
| `7d` | `rolling` | `6h` | 28 | Local civil 6-hour blocks (`00:00`, `06:00`, `12:00`, `18:00`), UTC RFC 3339 keys; fall-back `00:00–06:00` spans 7 real hours, spring-forward spans 5 |
| `30d` | `rolling` | `day` | 30 | Local civil midnights (`YYYY-MM-DD` keys) |
| `custom` | `custom` | `5m` / `hour` / `6h` / `day` / `week` / `month` | Aligned to `[start, end]` | Requires RFC 3339 `start` & `end` with span between 5 minutes and 365 days: `≤2h` → `5m`, `≤48h` → `hour`, `≤10d` → `6h`, `≤45d` → `day`, `≤210d` → `week`, `>210d` → `month` |
| `all` | `all` | `day` / `week` / `month` | First turn to last turn | `≤31d` → `day`, `≤180d` → `week` (Monday), `>180d` → `month`; bucket covering `now` is marked `partial: true` |
| `today` | `calendar` | `hour` | 24 | Legacy calendar day (`00`–`23` local clock hours) retained for older clients |

Every finite window exposes a top-level `window` object (`kind`, `start`, `end`,
`previousStart`, `previousEnd`, `timeZone`). Turns are assigned by execution
**start time** (`window.start <= started_at <= window.end`). Future starts are
excluded. Undated/invalid starts cannot be assigned to a finite window;
`coverage.excludedUndatedTurns` reports their device-wide count for the selected
origin without pretending to know whether they fall inside the window.

`all` includes undated persisted turns in its totals/model/workspace/origin/family/agent/thread
breakdowns. `coverage.undatedTurns` counts them. They have no daily/hourly/series bucket.
Finite `series` arrays are zero-filled in chronological order (oldest left, `now` right;
empty buckets are never dropped); `daily` is zero-filled across the local dates spanned by
a finite window, while `all` returns only dates with recorded executions. The totals can
therefore exceed the sum of daily rows by the number of undated turns. For `byThread`, turns
whose thread row was deleted retain their usage under a single `"deleted"` aggregate entry
(excluding `history_copy_of` fork copies): deleting a thread keeps its accounting rows (tokens,
model, times and price tier, no text), so totals do not shrink. Threads deleted before 0.14.54
left no such rows and stay uncounted; orphan rows are never fabricated. No unrelated devices are included; the client aggregates devices.

`today` adds 24 zero-filled local-clock `hourly` rows (`hour: 0..23`). Both repeated
fall-back hours share their clock-hour bucket; a skipped spring-forward hour stays
zero. Fractional offsets use the local clock hour. Other ranges omit `hourly`.

`completed`, `failed`, `interrupted` and `stopped` are terminal subsets of `turns`;
running and recovering turns remain in the total. An owner-initiated turn interrupted
before producing any output (empty `error`, zero output tokens, no non-user history
items) is counted in `stopped` rather than `interrupted` so owner cancellations before
output do not count as failures in the success rate (`completed ÷ (completed + failed +
interrupted)`), while failed turns, supervisor-restart/abandoned turns and post-output
interruptions remain failures. `durationSamples` counts terminal executions
with valid, ordered start/end timestamps. Average and median p50 use only those
samples; p50 averages the middle pair for even samples. No valid durations means
null, not zero. Duration is wall time including tools, user input and waits, not
model decoding time. An import with no final time contributes a turn but no
duration; known completion times are preserved during import.

`longestThreads` contains the top five threads by **mean** valid terminal-turn
duration in the selected range. `durationMs` is that mean. Workspace
`lastActivityAt` is the latest selected completion/start, or null if all included
turns are undated. Workspaces sort by turn count; model groups sort by known tokens.
`activeThreads` counts open running threads; `runningTurns` counts non-copy
inProgress rows whose thread is also running. Unconfirmed (`recovering`) turns are
in neither.
These are current persisted observations, not proof that a disconnected harness
is still executing.

## Tokens, requests and models

Every aggregate uses the same reporting helper over `token_usage_json`. When
native per-request snapshots exist, they replace the turn aggregate, **never add
to it**. Repeated snapshots of one `messageId`/`requestId` retain the largest final
output counter and count once. Parent and native subagent snapshots are grouped
under their actual reported models and priced at their observation times. Native
subagent calls are requests inside the owning execution, not extra thread turns.
Models are canonicalized with this device's existing pricing catalog and aliases.
When a turn's recorded model is a picker alias (`fable`, `opus`, `sonnet`, `haiku`,
`mythos`, `default`, including context-window suffixes such as `opus[1m]`), summary
aggregation counts it under the matching concrete model reported by the harness in
that turn or session; aliases with no matching concrete model in the session keep
their own row and are never guessed from unrelated models.

- `tokens` = recorded input plus output. Token source counters are normalized
  through the existing harness adapter, including session-counter deltas/resets.
- `inputTokens` includes cached reads and cache writes. `cachedTokens` and
  `cacheWriteTokens` are subsets of input; do not add them again to total tokens.
- `outputTokens` includes reasoning. `reasoningTokens` is a subset of output;
  do not add it again. One-hour cache writes are a subset of cache writes and
  retain their distinct rate in the pricing helper.
- `turns` on a model row means distinct executions touching that model, including
  missing-usage rows with a known recorded model. A mixed-model execution touches
  several rows, so **do not sum model-row turns to calculate total turns**.
- `requests` is the count of distinct recorded native response IDs when that
  count is known for every included execution. Otherwise it is null. A turn
  counter, output interval or tool event is never substituted for requests.
  `knownRequests` remains the confirmed subtotal when `requests` is null.
- `usageTurns` counts executions with any usable token evidence.
  `partialUsageTurns` counts executions missing usage or explicitly known to have
  partial evidence (for example imported parent-only Claude history).

### Cache hit rate, model families, thread lineage and efficiency

- **Cache hit rate** is defined everywhere as `cachedInputTokens ÷ inputTokens`
  (the share of prompt input satisfied from cache, since `inputTokens` already
  includes cached reads and cache writes). A bucket or group with zero input
  (`inputTokens == 0`) has **no hit rate (`null`, never `0`)**; time-series charts
  leave a gap rather than interpolating across zero-input buckets.
- **Cache savings estimate (`cacheSavingsUsd`)** sums the difference between
  uncached input pricing and cached-read pricing across priced requests only.
  When pricing is unavailable for cached reads, it stays `null` and the UI omits
  the savings subtitle.
- **Model families (`byFamily`, `series[*].byFamily`)** are classified by a
  single helper `usage::model_family` (mirrored on the client): `gpt` (OpenAI
  `gpt-*`, `o1`/`o3`/`o4`, `codex-*`), `claude` (including `opus`/`sonnet`/`haiku`/`fable`/`mythos`),
  `gemini`, `deepseek`, `grok`, and `other`.
- **Thread usage and lineage (`byThread`, `threadAncestors`)** groups usage by
  `threadId` (top 300 by tokens, plus one `isOthers` aggregate with `othersCount`
  and one `deleted` entry if persisted turns reference a removed thread). Each row
  includes `parentThreadId`, `rootThreadId`, `provider`, `agentId`, per-model
  subtotals (`models[]`), and sparse per-bucket totals (`series[]`). `threadAncestors`
  supplies metadata for zero-turn parent/root threads referenced by active delegates
  so clients can roll up multi-depth delegate trees accurately.
- **Time-bucketed series (`seriesGranularity`, `series[]`)** runs in a single pass
  in the requested timezone using the rolling/custom bucket rules above (`5m` for `1h`,
  `hour` for `24h` and legacy `today`, `6h` for `7d`, `day` for `30d`, and
  `day` / `week` / `month` for `all`; `custom` chooses granularity by window length).
  Each bucket carries `key`, optional `start`/`end` (RFC 3339 UTC) and `partial: true`
  when incomplete, plus `byModel[]` and `byFamily[]` with `inputTokens`, `cachedTokens`,
  `cacheWriteTokens`, `outputTokens`, `tokens`, `turns` and `costUsd`. Legacy
  `daily` and `hourly` arrays remain unchanged for older clients.
- **Per-model efficiency (`efficiency[]`) and parent-agent speed** only count
  trustworthy `generationSpeed` snapshots where `splitMethod == "parentStreamedRequests"`
  (see [turn token speed](turn-token-speed.md)). The API returns raw sums
  (`speedOutputTokens`, `speedOutputTimeMs`, `firstTokenMsSum`, `firstTokenRequests`,
  `speedTurns`, plus additive `speedRequests`, `burstRequests`, `subagentOutputTokens`,
  `llmTimeMs`, `prefillTokens`, `prefillTimeMs`, `decodeTokens`, `decodeTimeMs`,
  per-reason exclusion counts `excludedSubagentTurns`, `excludedNoOutputTurns`,
  `excludedUntrustedTurns`, `excludedMissingTurns`, and `speedMethod`) so clients
  divide total tokens by total time across devices instead of averaging averages.
  When no trustworthy snapshots exist, speed and first-token time stay unavailable
  (`—`) while sample counts and exclusion reasons remain inspectable in the expanded
  model row.
- **Activity heatmap (`activity`)** returns a `7 × 24` matrix (Monday `0` through
  Sunday `6`, local clock hours `0..23`) of turn counts in the requested timezone.
  In the Web UI, the `7 × 24` weekday × hour heatmap renders for windows of 7 days
  and longer (`7d`, `30d`, `all`, `custom ≥ 7d`); shorter windows (`1h`, `24h`,
  `today`, `custom < 7d`) display a single-row bucket intensity strip in the same
  panel slot so the layout stays stable.
- **Previous period (`previous`)** summarizes the immediately preceding window of
  equal elapsed length (`[window.start - (window.end - window.start), window.start)`
  for rolling and custom windows, yesterday's calendar day for legacy `today`, and
  `null` for `all`), including `byFamily` and `byModel` input/cached totals for
  hit-rate deltas.

Live Claude native usage includes observed parent and child snapshots once.
Native Claude scheduled-turn recovery (`claudeScheduledImport`) resolves pricing
keys with the same catalog and tier rules as live turns and scans companion
`subagents/agent-*.jsonl` logs alongside the session transcript so recovered
scheduled turns report complete usage and pricing. External Claude transcript
imports (`claudeImport`) retain parent request models and usage, but do not claim
to have backfilled every child log: their request/usage coverage stays partial.
Codex uses rollout turn totals in preference to a late ACP final-request
fallback, and subtracts cumulative baselines across resumed processes. Generic
ACP and Grok can report totals without request IDs: tokens remain usable while
request counts stay null. Context-window occupancy is never billable usage.

## Costs and completeness

Costs reuse this Supervisor's existing pricing helper, saved user overrides,
per-request models/times, fast mode, cache durations and long-context rates.
Relay-connected devices sync the account reference catalog on connect/reconnect,
on `pricing.changed` pushes, periodically while connected, and force a fresh
snapshot (`version: null`) whenever no catalog is cached or the cached snapshot
is at least 24 hours old; bundled prices in `config/codex-model-pricing.json`
remain a fallback for any model absent from (or marked `unpriced` in) an older
cached Relay snapshot, so offline or upgraded devices still price bundled models
immediately. Historical rows whose `pricing_model_key` or `pricing_tier_key` is `NULL` are
resolved on read against the live pricing catalog (including Relay-synced
catalogs and local overrides) and thread fast-mode tier; models absent from the
catalog remain unpriced (`unpricedTokens > 0`, lower-bound `≥`) and never receive
invented prices. Each `byModel[]` row also reports additive `unpricedReason` and
`unpricedReasons` (`noCatalog` when a Relay-mode device has not yet synced a
Relay catalog, `unknownModel` when the model lacks rates in the active catalog,
and `partialUsage` when turns are missing or partial), and `coverage` reports
`pricingCatalogSource`, `pricingCatalogSyncedAt`, and `pricingCatalogStale`. An owner-stopped turn with no recorded output contributes zero
usage rather than missing/partial usage so folding it under its session's
concrete model does not mark that model's cost incomplete.
`costUsd` is the **known priced subtotal**. An unpriced model does not erase priced
siblings or earlier turns. `unpricedTokens` counts known tokens lacking a usable
price. Entirely unpriceable nonempty groups have null cost; empty groups cost zero.
Missing usage cannot be expressed as a fabricated token number: it contributes
no known tokens, and is reported separately in coverage.

A UI should show a lower-bound cost when `unpricedTokens > 0` **or** usage coverage
is incomplete, and a missing value when no price is available. Price estimates
are API token estimates, not subscription invoices or hardware/tool costs.
Per-turn mixed-request `priceEstimate` also preserves priced siblings and adds
`unpricedTokens`/`pricePartial`. Historical custom-rate changes reuse saved request
snapshots when present; older totals cannot reconstruct missing request sizes,
models or times. Subscription-usage/allowance endpoints measure another quantity
and must not be added to token charges.

Statistics never open native transcript files or contact a harness. Imports,
explicit detail hydration and native scheduled recovery persist data through
their existing paths, so a later summary can gain evidence. There is no promise
that every run before installation, every external native session, or a missing
provider log has been recorded. `coverage.source: 'persisted'` and the coverage
counts describe the available ledger, not an account billing audit. Existing
missing timestamps/origins/child logs are not silently backfilled or inferred.

## Thread activity and compatibility

`GET /api/thread-activity?hours=24` remains an all-time per-thread map endpoint:
`turns`, tokens and costs are lifetime; `activeMs`/`hourlyMs` clip duration to the
requested UTC window and `totalMs` includes valid historical time. An open turn
adds time only while it is `inProgress` and its thread is `running`. Unconfirmed
recovering turns add no invented time after their last known bound. Completed imported
turns without end times add no time. Its tokens/prices now use the same normalized,
request-aware evidence and exclude marked fork context. `byOrigin` and
`usageCoverage` expose source counts and missing/partial usage; `pricePartial`
is true for unpriced tokens **or** missing/partial usage. This endpoint does not
provide finite-range model totals; clients must not attribute its lifetime usage
to a thread's current model or relabel it as today's activity.

The summary complements hardware metrics, watch/automation attribution and
subscription allowance rather than replacing those interfaces. The indexed
`julianday(started_at)` scan (migration 20) reads turn metadata only; finite ranges
never load timeline/tool payloads. HTTP computes on a blocking worker. Run the
focused production latency test with
`cargo test --release -p pockymoe-runtime stats_indexed_five_thousand_turns_under_150ms --lib -- --ignored --nocapture`.

## TypeScript DTOs

Fields added to existing endpoints are optional when consuming older devices.
`hourly` is present only for today. The current summary response is:

```ts
export type TurnOrigin = 'owner' | 'guest' | 'agent' | 'automation' | 'unknown';
export type ModelFamily = 'gpt' | 'claude' | 'gemini' | 'deepseek' | 'grok' | 'other';
export type UnpricedReason = 'noCatalog' | 'unknownModel' | 'partialUsage';
export type SeriesGranularity = '5m' | 'hour' | '6h' | 'day' | 'week' | 'month';
export interface UsageStats {
  turns: number;
  usageTurns: number;
  partialUsageTurns: number;
  requests: number | null;
  knownRequests: number;
  tokens: number;
  inputTokens: number;
  cachedTokens: number;
  cacheWriteTokens: number;
  outputTokens: number;
  reasoningTokens: number;
  costUsd: number | null;
  cacheSavingsUsd?: number | null;
  unpricedTokens: number;
}
export interface SeriesEntry {
  turns: number;
  tokens: number;
  inputTokens: number;
  cachedTokens: number;
  cacheWriteTokens: number;
  outputTokens: number;
  costUsd: number | null;
  unpricedTokens: number;
}
export interface StatsSummary {
  range: '1h' | '24h' | '7d' | '30d' | 'all' | 'today' | 'custom';
  origin: 'all' | TurnOrigin;
  generatedAt: string;
  window?: {
    kind: 'rolling' | 'calendar' | 'custom' | 'all';
    start: string | null;
    end: string;
    previousStart: string | null;
    previousEnd: string | null;
    timeZone: string;
  };
  totals: UsageStats & {
    completed: number;
    failed: number;
    interrupted: number;
    stopped?: number;
    durationSamples: number;
    avgDurationMs: number | null;
    p50DurationMs: number | null;
    speedTurns?: number;
    speedOutputTokens?: number;
    speedOutputTimeMs?: number;
    firstTokenMsSum?: number;
    firstTokenRequests?: number;
  };
  daily: Array<UsageStats & { date: string; failed: number }>;
  hourly?: Array<UsageStats & { hour: number; failed: number }>;
  byModel: Array<UsageStats & {
    model: string;
    lastActivityAt?: string | null;
    unpricedReason?: UnpricedReason | null;
    unpricedReasons?: UnpricedReason[];
  }>;
  byFamily?: Array<UsageStats & { family: ModelFamily; lastActivityAt?: string | null }>;
  byAgent?: Array<UsageStats & { agent: string; lastActivityAt?: string | null }>;
  byThread?: Array<UsageStats & {
    threadId: string;
    title: string;
    workspaceId: string | null;
    workspaceLabel: string | null;
    provider: string | null;
    agentId: string | null;
    parentThreadId: string | null;
    rootThreadId: string | null;
    lastActivityAt: string | null;
    deleted?: boolean;
    isOthers?: boolean;
    othersCount?: number;
    models: Array<{ model: string; tokens: number; turns: number }>;
    series: Array<{ key: string; tokens: number; costUsd: number | null; turns: number }>;
  }>;
  threadAncestors?: Array<{
    threadId: string;
    title: string;
    workspaceId: string | null;
    workspaceLabel: string | null;
    provider: string | null;
    agentId: string | null;
    parentThreadId: string | null;
    rootThreadId: string | null;
    lastActivityAt: string | null;
  }>;
  byOrigin: Array<UsageStats & { origin: TurnOrigin; lastActivityAt?: string | null }>;
  byWorkspace: Array<UsageStats & {
    workspaceId: string; label: string; failed: number;
    lastActivityAt: string | null;
  }>;
  longestThreads: Array<{
    threadId: string; title: string; workspaceId: string; durationMs: number;
  }>;
  seriesGranularity?: SeriesGranularity;
  series?: Array<SeriesEntry & {
    key: string;
    start?: string;
    end?: string;
    partial?: boolean;
    byModel: Array<SeriesEntry & { model: string }>;
    byFamily: Array<SeriesEntry & { family: ModelFamily }>;
  }>;
  efficiency?: Array<{
    model: string;
    turns: number;
    completed: number;
    failed: number;
    interrupted: number;
    stopped?: number;
    durationSamples: number;
    avgDurationMs: number | null;
    p50DurationMs: number | null;
    speedTurns: number;
    speedOutputTokens: number;
    speedOutputTimeMs: number;
    firstTokenMsSum: number;
    firstTokenRequests: number;
    speedRequests?: number;
    burstRequests?: number;
    subagentOutputTokens?: number;
    llmTimeMs?: number;
    prefillTokens?: number;
    prefillTimeMs?: number;
    decodeTokens?: number;
    decodeTimeMs?: number;
    excludedSubagentTurns?: number;
    excludedNoOutputTurns?: number;
    excludedUntrustedTurns?: number;
    excludedMissingTurns?: number;
    speedMethod?: string | null;
  }>;
  activity?: number[][];
  previous?: {
    turns: number;
    completed: number;
    failed: number;
    interrupted: number;
    stopped?: number;
    tokens: number;
    inputTokens: number;
    cachedTokens: number;
    cacheWriteTokens: number;
    outputTokens: number;
    reasoningTokens: number;
    costUsd: number | null;
    cacheSavingsUsd?: number | null;
    unpricedTokens: number;
    usageTurns: number;
    partialUsageTurns: number;
    durationSamples: number;
    avgDurationMs: number | null;
    p50DurationMs: number | null;
    speedTurns: number;
    speedOutputTokens: number;
    speedOutputTimeMs: number;
    byFamily: Array<{ family: ModelFamily; inputTokens: number; cachedTokens: number; tokens: number; costUsd: number | null }>;
    byModel: Array<{ model: string; inputTokens: number; cachedTokens: number; tokens: number; costUsd: number | null }>;
  } | null;
  activeThreads: number;
  runningTurns: number;
  coverage: {
    source: 'persisted';
    missingUsageTurns: number;
    partialUsageTurns: number;
    unknownOriginTurns: number;
    undatedTurns: number;
    excludedUndatedTurns: number;
    excludedHistoryCopies: number;
    pricingCatalogSource?: 'relay' | 'bundled';
    pricingCatalogSyncedAt?: string | null;
    pricingCatalogStale?: boolean;
  };
}
export interface ThreadActivityAdditions {
  byOrigin?: Partial<Record<TurnOrigin, number>>;
  usageCoverage?: {
    source: 'persisted';
    usageTurns: number;
    missingUsageTurns: number;
    partialUsageTurns: number;
    requests: number | null;
    knownRequests: number;
    unpricedTokens: number;
  };
}
```

On PC, device management and statistics share `/desktop/devices`, in the desktop
client and in a browser signed in to the relay. The top **Devices / Sharing** tabs
keep totals and the amber share review count. Sharing retains `tab=shared` and
`dir=out` in the URL and uses the same SharedAccessPanel and permission dialogs.
**Protect all devices** appears before **Add device** when a device is known to be
unprotected. Device cards link to Workspaces; offline cards retain their state and
cached-data explanation. Device details retain sharing, isolation, setup commands,
token replacement and removal. Incoming shared access remains in Sharing.

Wide signed-in browsers use the same Devices workbench, rail entries and activity
section as the desktop client. The redundant ProductHeader is absent. Workspaces
and account settings reuse their existing workbench frames too. One retained
`PersistentWorkbenchNavigation` owns the browser rail/sidebar DOM across Devices,
threads and workspaces, including sidebar folding, width and scroll. Sidebar
threads open the browser conversation UI; focused viewing uses the same activity
read marks as the client. Native window controls, updater,
drag regions and pet remain outside the browser.

The browser shell owns one account-scoped `DesktopIndexStore`; Devices consumes
it rather than starting a route-local index. Navigation reads owned devices from
that index, while shared grants retain their scoped fallback reads. The Web map
dialog also consumes the index and enables activity reads only while open. Leaving
Devices does not stop the shell; leaving the shell or signing out releases its
connections. A focused transcript may still own its existing thread-specific
stream, rather than another account-wide set of streams.

The browser map remains its existing dialog over the workbench. Settings remains
its existing settings window/full-screen route for this browser and the account
(preferences, notifications, plugins); a device's own settings are its page's
Settings tab, and the window links there in one line. Workspace/thread creation, import,
share review, relay landing/help, authentication and admin pages retain their
separate flows; they do not use the Devices/workspaces/account route frame.

Old `/relay-devices` links (the phone's former device page, and links the native
shells may open) use a replace redirect to `/desktop/devices` on every surface,
preserving the complete query, including `tab`, `dir`, `shareDevice` and `action`.
Signed-out visitors go to the sign-in portal. Phones and mobile hosts use the same
pages as a computer (issue #115).

### Device center

`/desktop/devices/:id` is the one home of a device, with three tabs in the address
(`?tab=`): Overview (the default: its readings and its statistics), Settings
(`?tab=settings&section=`: its name, connection, setup commands and token,
isolation, then Supervisor, Harnesses, upstreams, resources, persistent sandboxes
and workspace defaults, each acting on this device) and Access (who it is shared
with). The header names the device, its state (online since or last seen, the
encrypted connection, protection, isolation, shared for control), an Open button
to its workspaces and its one ⋯ menu. The device's "Settings…" action opens the
Settings tab; older `?action=settings` and `?action=update` links do too, and the
parameter goes. On the overview, the statistics scope (`统计范围`: all devices or
one) moves between the overview and a device's Overview. On a phone the overview
lists the devices first and folds the statistics below them.

A device switcher tops the sidebar of the thread, workspace and device pages in a
computer's navigation shell: the account's devices, then those shared with it
(marked with who shared them, read from the relay portal and not indexed), then
"Manage this device…" (an owned device's Settings tab) and "All devices".

The account usage list shows only devices with usage for the chosen metric, highest first, eight per page. A device without statistics for the range, because it is offline or its Supervisor is older than 0.13.42, is counted below the list and not shown as zero.

The hourly charts sum devices with valid hourly summaries independently. A legacy
summary cannot blank capable siblings. Only when none have hourly summaries does
the turns chart use the labelled runtime estimate; token/cost buckets remain
unknown. Both captions name excluded older devices through an Info mark; a known
empty range is not excluded. Offline/missing responses alone do not prove an old
version.

Device usage rows expand in place to model totals, then workspace totals. Models
use the same metric ordering, token coverage and lower-bound/unknown pricing as
the account table. Activity-only fallback devices explicitly have no model
breakdown; current thread models never supply historical attribution. The Web no
longer presents longest-thread rankings; the runtime summary API remains compatible.

Display labels unwrap serialized JSON array IDs to their last string element and
merge equal labels in both model tables. `<synthetic>` remains in totals as muted
“System generated”. Full model labels are available through Info, with
`MiddleName` retaining both ends of long labels. New turn admissions and usage-event ledger writes normalize
these labels without changing opaque ACP session settings or rewriting old rows.

Usage charts and rows share twelve `--usage-category-1` through
`--usage-category-12` CSS tokens plus `--usage-other` and the five token-composition
tokens (`--usage-comp-input`, `--usage-comp-cache-read`, `--usage-comp-cache-write`,
`--usage-comp-output`, `--usage-comp-reasoning`), with light/dark defaults that
theme packs may override. One unified `entityColor` function (`desktop/devices/model.ts`,
provided by `UsageColors`) assigns slots across the model table, donut, usage map,
thread chips and every chart from each entity type's **all-time usage order** (from
the account's widest unfiltered summary per device, never alphabetical), so every
entity keeps the exact same colour across views, windows, metrics and top-N changes.
Entities outside the first twelve all-time slots receive a deterministic mixed shade
wherever shown individually and `--usage-other` only where actually folded (or for
sentinel buckets such as `unknown` / `<synthetic>`). Which entities get their own
series versus folding into "Other" in stacked bars and cache-hit curves is decided
strictly by **current-view usage** (top 12 models or devices by the active metric;
top 6 root threads; remaining entities listed in the "Other" tooltip). Tooltips,
chart readouts, data-table toggles and row labels keep every view readable without
relying on colour.

### Rolling windows, loading, breakdown, usage map and trends

- **Rolling windows & persistence**: the range control defaults to rolling **24h**
  (`1h`, `24h`, `7d`, `30d`, `All`, plus a `Custom…` dialog accepting 5 minutes to
  365 days ending now) and remembers the choice per browser (`localStorage` key
  `pockymoe.statsWindow.v1`, overridden by explicit `?range=` URL params including
  legacy `?range=today`). Every statistics block—device cards, key figures,
  breakdown, usage map, trends, cache hit rate curve, activity panel and "Usage by
  device"—uses the same window. When an older device rejects a rolling or custom
  range with HTTP 400, the client falls back to the nearest calendar range (`today`
  for `1h`/`24h`/`custom ≤ 36h`, `7d` for `≤ 14d`, `30d` for `≤ 60d`, `all`
  otherwise). Older devices that need updating or fell back are deduplicated into a
  single compact top-level banner with a count, disclosure toggle, and per-device
  update links (`/desktop/devices/:id?tab=settings&section=device`).
- **Loading state**: while the first answers for a range/origin load, each statistics
  block renders a final-shape skeleton reusing `.product-skeleton` (no shimmer under
  `prefers-reduced-motion`) with a thin determinate progress bar (`Reading N devices ·
  M returned`). Devices appear incrementally as they answer; cached copies stay visible
  dimmed with an `"Updating"` badge until replaced, so values never flash to zero.
  Failed or offline devices appear in the missing-statistics footer count rather than
  as zeros. When no device has a turn to count, or none can be read, the figures,
  breakdown and charts give way to one sentence with its next step (`UsageEmpty.tsx`):
  show all time, clear the origin filter, start a thread, or update the device. With
  turns but no model price, the cost views link to Model pricing on the account page
  (`/relay-account#model-pricing`).
- **Key figures row**: six summary cards (Tokens, Equivalent cost with `≥` when
  unpriced/partial, Turns with success rate, Cache hit rate with savings estimate when
  computable, Average & median turn duration, Parent-agent combined output speed)
  each show neutral-colour deltas against `previous` (omitted for `all`). When the
  previous window had zero activity while the current window is non-zero, the tile
  shows a `"New"` badge; tiny prior baselines or extreme percentage spikes (`> 500%`)
  hide the noisy percentage delta rather than printing misleading jumps.
- **Breakdown & Usage map**: a "Group by" control switches the donut and sortable
  table (including the 5-segment token composition bar and search filter) across
  Model, Thread, Workspace, Device, Agent, Family and Origin. The **Model** grouping
  absorbs per-model efficiency directly (replacing the former separate bottom
  efficiency section): desktop (`1440 px`) displays eight columns including sortable
  **Output speed**, medium widths (`≤ 900 px`) drop Turns and Composition into the
  expanded row, and phone (`≤ 560 px`) renders labelled two-line cards keeping Model,
  Tokens, Cost and Output speed visible. When only some devices measure speed for a
  model, the cell displays the measured speed from those devices (never `—`) with a
  coverage tooltip and Info mark (`Measured on M of N devices, X of Y turns`); `—`
  appears only when no device measured it. The `≥` cost Info popover lists each
  device that sent unpriced or partial-usage tokens for that model, its unpriced
  token count and reason, a direct update link per device, and an **Update all**
  action on the account overview. Expanding a model row displays combined output
  speed, first-token time (TTFT), prefill and decode speeds where recorded, success
  rate, average/median turn duration, measured vs excluded turns/requests
  (sub-agents, tools/no output, untrusted samples, no record, burst requests, excluded
  sub-agent output), the measurement method, a **By device** split (turns, tokens,
  cost, speed) whenever the model ran on more than one device, and token composition.
  Thread rows roll
  up delegates under their root thread with `AgentChip`, coloured model chips (up to
  three + `+n`), recursive expansion, clickable titles and an inline detail card. A
  "Table / Map" toggle renders a squarified treemap reusing shared UI `squarify`,
  nesting delegates inside their root block (replaced by the ranked list on phone).
  The "Usage by device" list remains immediately below the breakdown.
- **Interactive chart legends (`useChartSeriesState` + `ChartLegend`)**: every chart
  on the page (stacked usage bars, cache hit rate trend, activity strip/heatmap,
  device usage list and breakdown donut) shares one legend hook and component.
  Hovering or keyboard-focusing a legend item or chart mark emphasises that series
  and dims siblings (using non-colour cues plus `:focus-visible` outlines); clicking
  toggles series visibility and persists hidden IDs per chart for the session in
  `sessionStorage`. Legends wrap cleanly across lines, and folded `"Other"` buckets
  list their constituent items in both a hover/focus tooltip and a touch-accessible
  Info popover.
- **Trends, partial buckets & older-device fallback**: when at least one device provides
  `series[]`, the Trends section shows stacked bars (by Model, Family, top-6 Threads +
  Other, or Device) aligned left = oldest → right = Now (`现在`) with empty buckets
  retained, date boundaries shown where sub-day windows cross midnight, and the
  in-progress final bucket marked with a dashed outline; the cache hit rate curve per
  family or per model (0–100% axis, 2 px lines, point markers, explicit gaps on
  zero-input buckets, hollow circles with dashed connectors and sample size in the
  readout for low-sample buckets with `< 2` turns or `< 5,000` input tokens, dashed
  final segment + open dot into partial buckets, crosshair readout, wrapping legend
  instead of colliding inline end labels, and a summary side table that stacks below
  the chart at medium/narrow widths to prevent clipping); and the activity panel
  (7×24 weekday × hour heatmap for `7d` and longer; single-row bucket intensity strip
  in the same grid slot for `1h`, `24h`, `today` and shorter custom windows, with an
  interactive intensity-band legend) — each with a reachable data-table view. Mixed
  fleets display data from updated devices with the single top-level banner and
  compact per-panel Info marks for omitted older devices; fleets where no device
  supplies `series[]` fall back cleanly to the legacy hourly/daily charts.
