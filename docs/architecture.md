# Architecture

Pockymoe is a self-hosted control plane for personal coding-agent sessions.

```text
Browser / mobile WebView / native macOS app
  -> Supervisor (Axum, this repo)
      -> Runtime trait
           -> ACP stdio + thin harness adapters
           -> native protocol router -> Codex app-server
           -> deterministic fake runtime (tests)
      -> SQLite journal (threads, turns, history items)
  -> optional Relay (outbound device tunnel)
```

## Ownership

| Crate | Owns |
| --- | --- |
| `crates/protocol` | JSON DTOs shared with the React client |
| `crates/runtime` | SQLite journal, workspace files, ACP catalog, fake runtime, thread service |
| `crates/supervisor` | HTTP + WebSocket + relay tunnel client, device side of [account key trust](account-key-trust.md) |
| `crates/relay` | Public accounts and encrypted account vaults, devices, shares |
| `crates/cli` | `pockymoe` binary |

## Module layout

ACP harness differences stay under `crates/runtime/src/acp/` — `catalog.rs` holds the
command catalog, `capabilities.rs` the capability overlays, and per-harness
adapters (`grok.rs`, `codex_bridge.rs`, `deepseek.rs`) sit alongside them.
Supervisor code does not special-case Codex vs Grok. The protocol router under
`runtime/src/native/` runs Codex and Claude on their direct backends unless the
thread was created under the ACP agent (agent key `acp:codex`), keeping backend
affinity for loaded sessions. See
[native harness protocols](native-harnesses.md).

Large modules follow a `foo.rs` + sibling `foo/` convention: the parent file
keeps the public surface and the directory holds cohesive internals. Existing
examples are `runtime/src/service.rs` + `service/{reliability,update}.rs`,
`runtime/src/upstreams.rs` + `upstreams/discovery.rs`,
`supervisor/src/secure_transport.rs` + `secure_transport/streams.rs`, and
`relay/src/auth_api.rs` + `auth_api/passkeys.rs`. Prefer extending that pattern
over growing a single file; see [code-structure.md](code-structure.md) for the
current size inventory and the modules that most need it.

## Persistent sandboxes

[Persistent sandboxes](environments.md) are separate devices, not an execution
backend: each is a Dokploy container running its own Supervisor, with its own
identity and Relay registration. The host Supervisor only provisions them
(`environment.rs` for connections and path policy, `sandbox.rs` for records,
lifecycle and the Compose spec); every thread on the host runs on the host.
Org sandboxes add signed records and a provisioner ([org sandboxes](sandboxes.md)).

## Clients

Native Android/iOS/Windows clients are not duplicated in this rewrite. They keep
talking to the same HTTP/WS contract from `main`. The React thread surface stays
in `pockymoe-thread-ui`, consumed by `apps/supervisor-web` as
`@pockymoe/thread-ui` and `@pockymoe/shared`.

The native macOS/iOS/Android client apps live in a separate repository,
[`dufangshi/pockymoe-app`](https://github.com/dufangshi/pockymoe-app) (formerly
`remote-codex-app`), not in this tree. `apps/windows-device-manager` is an
independently released bootstrap; see AGENTS.md for its release boundary.

## History payloads and compression

Thread history is served in three shapes: `GET /api/threads/{id}?view=summary`
(user messages, the final reply, manual compaction notices and background anchors per completed turn),
`?view=full` and `GET /api/threads/{id}/turns/{turnId}/detail`. Every shape
defers `commandExecution` and `fileChange` output: the item carries
`hasDeferredDetail: true` instead of `detailText`, and the UI loads it from
`GET /api/threads/{id}/items/{itemId}/detail` (`{id, kind, title, text}`) when
the item is opened. WebSocket item events use the same deferral.

Each history page reads the count, cursor, turn metadata and items from
one committed SQLite snapshot. Full pages, expanded turns and selected-turn
exports decode large details on the same bounded reader pool, leaving
the writer available. Summaries prefer a reader with a 4 MiB page-cache
target and can also use a second reader with a 16 MiB target. Only the
second reader handles full reads, so concurrent exports leave capacity
for summaries. SQLite grows these caches on demand. A request waits for a
reader before starting a blocking job. A summary scans each turn once in
display order, returning item JSON only for conversation and background
entries. The WAL writer can commit new output throughout the read. A cancelled
request leaves an already running read in charge of its slot and the database
owner lock until the job ends.

A summary turn whose operations are deferred also carries `activity`: counts of
`commands`, `fileChanges`, `changedFiles`, `addedLines`, `removedLines`, `reads`,
`searches`, `tools`, `agents`, `reasoning` and `failed` (zero counts omitted), and
`fileCount`, the number of distinct changed paths, and `files`, up to forty of
them with the latest edit's `itemId` and its line counts (a multi-file patch credits its counts to its first path). The transcript
uses it for the folded turn's work line ("Worked for 51s · edited 2 files +64 −3 ·
6 commands") and its changed-file names, whose diffs load on demand through the
item detail endpoint. `segments` repeats the counts for each stretch of operations
with `before`, the id of the conversation item that follows it (null at the end),
and the stretch's `startedAt` and `endedAt`.

`narration=1` on the summary view keeps every reply with text in summary turns.
The Web sends it when Settings → Preferences → Thread timeline auto-collapse is
off: completed turns then show the agent's narration with each stretch of work as
a folded run, and opening a run loads the turn detail.

Summary reads use the execution observer's saved state instead of waiting on a
new backend probe. For `inProgress` and `recovering` turns, and interrupted turns
with more than 30 items, the summary keeps all prompts plus the latest 12
conversation items (including native wait/task notices). `deferredItemCount`
counts the rest. Activity totals cover all work, with segments grouped around
the visible messages. When a turn ends, older items are archived in batches
before broadcasting only the last 30 final item updates and the outcome.

`GET /api/threads/{id}/turns/{turnId}/detail?tail=N` returns all `userMessage`
items and the latest `N` non-prompt items, with `earlierItemCount` for loading
the rest on demand. The reader skips decompression of older details. Local Codex
imports are normalized before slicing. Without `tail` the full turn is available.

Clients that send `compact=1` on those three endpoints get compact items
(`history::compact_turn`):

- `detailText` is deferred for every tool kind (`commandExecution`,
  `fileChange`, `fileRead`, `webSearch`, `toolCall`, `agentToolCall`,
  `skillToolCall`); other kinds (reasoning, images, notices) keep it;
- `previewText` is omitted when it equals `text`, except for `fileChange`,
  whose summary badges read `previewText`; readers fall back to `text`;
- `sourceTurnId` is omitted when it equals the parent turn's `id`; readers
  fall back to the turn. Live items outside a turn keep it.

The Web sends `compact=1`; native apps, the CLI and older Web builds do not and
keep the full encoding. Older Supervisors ignore the parameter.

`beforeTurnId` pages to the turns before that turn. A cursor that is not a
turn of the thread, because it was deleted while the client paged or belongs to
another thread, returns 409 `conflict`; the client reloads the newest turns
instead of receiving them again as an older page. The CLI transcript returns
`before turn not found` for the same case.

`GET /api/threads/{id}/export-turns?view=outline` lists every turn of a thread
with its user messages, in order: `turns[].prompts[]` of `itemId`, `createdAt`,
`origin` and the first 280 characters of `text`, without the quoted block in
front. It reads turn metadata and user messages only, never starts a harness,
and has the access rules of the thread itself. The Web's prompt list uses it for
turns it has not loaded. Older Supervisors ignore `view` and answer the export
picker's `userPromptPreview`, one per turn.

HTML exports (`GET /api/threads/{id}/exports/html`), their turn picker
(`GET /api/threads/{id}/export-turns`) and public links read only what they
include. SQL picks the exported turns (`mode=latest` newest `limit`, or
`mode=selected` `turnIds`) and their position in the thread from turn metadata,
then loads those turns' items in one query; the picker reads turn metadata and
user messages only. A public link loads its selected turns and the turns after
it was created, never the rest of the thread, and publishes their prose with
operations as counts only ([public links](account-key-trust.md#public-links)).

The local listener and outbound Relay tunnel share one Axum router for their
Supervisor. The tunnel keeps the router across reconnects and uses
`TCP_NODELAY` for small frames. Plain and encrypted HTTP requests each carry
their own authorization context. A profile or peer revocation takes effect
without replacing the router. In hosted mode, listeners on the same Supervisor
share the live Treer hub through a weak reference in the host registry.

HTTP responses are compressed (gzip or brotli, by `Accept-Encoding`) when the
body is at least 1 KB of text, JSON, JavaScript, XML or SVG. SSE, WebSocket
upgrades, images, archives, other binary types and range responses stay
identity. Relay requests are dispatched in-process without `Accept-Encoding`;
their bodies are compressed inside the encrypted envelope instead, see
[relay-security-operations.zh.md](relay-security-operations.zh.md).
