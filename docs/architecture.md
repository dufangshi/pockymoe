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

## Execution environments

The original Supervisor remains the only device and authority for a thread.
[Dokploy environments](environments.md) add an execution backend, rather than a
second Supervisor. Rust `environment.rs` owns lifecycle, storage proofs, resource
budgets and generation; `execution.rs` carries the selected thread/environment
through async and blocking work. `execution/worker.rs` implements the bounded
stdio process/file protocol inside the container. Docker exec transports that
protocol without a PTY; terminal UI requests use a separate Docker PTY.

ACP fs/terminal callbacks restore the owning process's execution context. File,
Git, command, managed-worktree and preview operations select the same backend;
a stopped, stale or unsupported backend returns an error. New isolated threads
bind stopped storage before their thread row becomes visible and defer native
initialization until the environment runs. Existing threads explicitly release
the native session before rebinding. Children inherit the binding.

The host's restricted Unix gateway exposes thread-scoped CLI operations and an
API model broker. A separate CONNECT broker grants exact public HTTPS hosts.
Neither exposes the general Supervisor HTTP service or its machine identity.
The worker receives ephemeral capabilities; management and upstream credentials
remain on the host. Native subscriptions and host global MCP/auth configuration
are unsupported in this backend. The environment record and worker protocol are
provider boundaries; E2B has no adapter in this release.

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
(user messages, the final reply and background anchors per completed turn),
`?view=full` and `GET /api/threads/{id}/turns/{turnId}/detail`. Every shape
defers `commandExecution` and `fileChange` output: the item carries
`hasDeferredDetail: true` instead of `detailText`, and the UI loads it from
`GET /api/threads/{id}/items/{itemId}/detail` (`{id, kind, title, text}`) when
the item is opened. WebSocket item events use the same deferral.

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

For an `inProgress` turn, `?view=summary` keeps prompts, native wait/task notices
and at most the latest 12 `agentMessage` items (`history::summarize_running_turn`),
counting earlier omitted items in `deferredItemCount` while preserving full
`activity` counts. `GET /api/threads/{id}/turns/{turnId}/detail` reads only the
requested turn's metadata row and accepts an optional `tail=N` query parameter
(`history::slice_turn_tail`) that returns all `userMessage` items plus the latest
`N` non-prompt items and sets `earlierItemCount` so the Web can render a long
running turn's latest steps immediately and fetch earlier steps on demand.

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

HTML exports (`GET /api/threads/{id}/exports/html`), their turn picker
(`GET /api/threads/{id}/export-turns`) and public links read only what they
include. SQL picks the exported turns (`mode=latest` newest `limit`, or
`mode=selected` `turnIds`) and their position in the thread from turn metadata,
then loads those turns' items in one query; the picker reads turn metadata and
user messages only. A public link loads its selected turns and the turns after
it was created, never the rest of the thread.

HTTP responses are compressed (gzip or brotli, by `Accept-Encoding`) when the
body is at least 1 KB of text, JSON, JavaScript, XML or SVG. SSE, WebSocket
upgrades, images, archives, other binary types and range responses stay
identity. Relay requests are dispatched in-process without `Accept-Encoding`;
their bodies are compressed inside the encrypted envelope instead, see
[relay-security-operations.zh.md](relay-security-operations.zh.md).
