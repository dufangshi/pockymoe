# Turn output token speed

`tokenUsage.generationSpeed` is optional; historical turns without trustworthy
timing do not receive an invented wall-clock speed. Runtime events start the LLM
clock at turn admission and pause it while parent tools or non-model waits are
running (committed tool executions, parallel tool batches, permission and user
input requests, Claude `nativeBackgroundWait` episodes, and native Codex
`sleep` waits). The clock resumes once every outstanding tool and wait clears.
Model response latency and reasoning stay inside model time; tool execution and
non-model waits are excluded.

## Parent-only output and usage scope

Speed is measured on **parent** output tokens only (`parentOutputTokens`);
sub-agent output billed to the turn is tracked separately in
`subagentOutputTokens` and shown as a note in the speed popup rather than
inflating the parent's rate. Sub-agent tool calls (tagged with
`parentToolCallId`) never pause or advance the parent clock.

Each normalized usage report tags `last` with `lastScope`:

- `"request"` — `last` describes a single parent API request (Claude native or
  JSONL rollout, Codex native or rollout, DSH, and Grok request deltas).
- `"turn"` — `last` is a whole-turn or per-prompt aggregate (plain ACP
  `PromptResponse.usage` such as Antigravity, or flat/total-only payloads).

For plain ACP turns that run multiple `session/prompt` continuations (for
example steering), `PromptResponse.usage` reports are summed across prompts
within the turn without double-counting. A turn-scope report is attached to a
single request and recorded as a context step **only** when the turn had at
most one model request; multi-request turn-scope totals are never attributed to
one request or written as fake single-request steps in `context_steps`.

## Live speed and finished turns

The live footer displays the **latest confirmed response interval**: the
parent's actual output token delta divided by the LLM time accumulated since
the previous report. Output includes reasoning and tool arguments, matching
billing. Response latency, including time to first output, is included; tool
lifecycles and non-model waits are excluded. While a new response is still
waiting to report tokens, the last confirmed rate stays visible rather than
dividing old tokens by that new wait. Before the first actual usage report, the
UI displays `— tok/s`, never a character-count estimate.

Finished turns use confirmed parent output divided by confirmed response time
(`outputTimeMs`). The turn head shows the same `averageOutputTokensPerSecond`
while the turn works, so unreported idle tails after the last counter cannot
dilute this value. Historical timing and the legacy trailing 60-second fields
remain supported by the UI. Total tokens, price and speed stay inline;
input/output/cache breakdowns live in price details.

## Model clock accuracy and self-healing

- **Streaming tool arguments**: on native Claude, a `tool_use` opened by
  `content_block_start` is tagged `inputStreaming: true` and keeps the model
  clock and decode window running across `input_json_delta` frames until the
  committed `assistant` `tool_use` arrives and execution actually begins. If
  steering discards an uncommitted streaming tool call, it never freezes the
  clock.
- **Non-model waits**: permission requests, Claude `nativeBackgroundWait`
  notices (`status: "waiting"`), and native Codex `sleep` items (forwarded via
  the internal `runtime.timing.updated` signal without adding a transcript row)
  all pause the model clock.
- **Backgrounded or abandoned tools**: sibling parallel tool calls launched by
  one response stay paused together until all of them finish. If a tool is
  backgrounded or abandoned and the model later streams newer output (strictly
  after the tool started) or reports a subsequent parent request, the stale
  tool is evicted so the model clock resumes, and late stdout deltas for that
  evicted tool do not re-pause the clock.

## Usage sources

Usage counters arrive at API-request boundaries, not necessarily per streamed
token. Claude ACP may only report context occupancy during a turn, so the
runtime also reads native assistant JSONL usage as each response completes,
including the response leading to the first tool call. Repeated content blocks
sharing a native message ID are snapshots, never additive token charges. Old
turns, sidechains and unrelated sessions are excluded. Late ACP summaries
cannot overwrite native turn totals. If native usage is unavailable, ACP usage
remains the fallback. Codex retains its native rollout reader. Parent and
sub-agent totals are maintained incrementally in O(1) as records arrive. Final
timing is stored with turn usage and survives reload and restart. Tools never
alter billable token counts or price categories.

## Per-request split and invariants

Corrected snapshots carry `splitMethod: "parentStreamedRequests"` and
`usageScope`. Stored turns are never rewritten; older snapshots (including
legacy `splitMethod: "streamedRequests"` and snapshots with no `splitMethod`)
are displayed as combined speed only in the UI.

- **Model call count (`llmRequests`)**: uses the exact count of parent API
  requests (`parentRequests`) wherever per-request records exist (Native and
  ACP Claude, Native and ACP Codex, DSH, and Grok), plus the in-flight request
  while a turn is active. On turn-only harnesses without per-request records
  (Antigravity and other plain ACP adapters), `llmRequests` falls back to the
  tracker's observed count of requests that produced output.
- **Streamed split**: first-token, prefill and decode come only from requests
  that have their own parent report and visibly streamed for at least 300 ms.
  - Replies delivered in one piece (`< 300 ms`) or flushed as a heavily
    front-loaded server-buffered burst (hundreds of buffered tokens released in
    the opening 300 ms followed by a much slower tail, or a burst dump after a
    long wait) are counted in `burstRequests` and excluded from first-token,
    prefill and decode.
  - Thinking is timed and counted with decode only when streamed in full
    (streamed bytes plausibly cover reported reasoning tokens, as with local
    models); short thinking summaries do not pull hidden reasoning tokens into
    decode.
  - Decode is omitted when visibly streamed UTF-8 bytes are fewer than the
    claimed decode tokens (`< 1 byte/token`), preventing hidden reasoning or
    unstreamed tool JSON from producing inflated decode rates.
- **Enforced invariants**: every emitted snapshot satisfies
  `outputTimeMs <= llmTimeMs <= wall time`, `decodeMs <= llmTimeMs`,
  `decodeTokens <= parent output`, `prefillTokens <= parent uncached input`,
  and `firstTokenRequests + burstRequests <= llmRequests`.

## Per-harness limits

| Harness | Usage scope | `llmRequests` source | Sub-agent separation | Non-model waits excluded | Split limits |
| --- | --- | --- | --- | --- | --- |
| Native Claude | Per-request (JSONL or stream `message_delta`) | Exact parent record count | Parent vs child separated (`subagentOutputTokens`, `parentToolCallId`) | Tools, permissions, `nativeBackgroundWait` | Streaming tool JSON timed via `input_json_delta`; server-buffered bursts and summarized thinking filtered |
| ACP Claude | Per-request (native JSONL reader) | Exact parent record count | Parent vs child separated | Tools, permissions, `nativeBackgroundWait` | ACP does not send `input_json_delta`; requests dominated by unstreamed tool JSON or server bursts omit decode |
| Native Codex | Per-request (rollout reader + `thread/tokenUsage/updated`) | Exact parent rollout delta count | Parent vs sub-agent rollouts separated | Tools, permissions, `sleep` items | Reasoning summaries excluded from raw decode; code-mode `exec` calls without visible stream stay in combined speed |
| ACP Codex | Per-request (rollout reader) | Exact parent rollout delta count | Parent vs sub-agent rollouts separated | Tools, permissions, ACP wait tools | Same as Native Codex where stream chunks are exposed |
| DSH / Grok | Per-request deltas (`AdapterUsageAccumulator`) | Exact parent delta count | Parent vs child flagged on usage events | Tools, permissions | Full split when streamed; burst replies excluded |
| Antigravity / plain ACP | Turn-scope (`PromptResponse.usage`, summed across prompts in a turn) | Tracker observed request count | Not separated by protocol | Tools, permissions | Multi-request turns show combined speed and call count only with a turn-only notice; single-request turns can split |

Harness notices (ACP `notice` updates, advertised with `clientCapabilities.session.notices`)
become their own `generic` items with `origin: "sessionNotice"` and a `severity`:
Codex's warning about an unknown (local) model no longer arrives as reply text, so
it neither joins the answer nor counts as the first token.

Local-model accuracy check (opt-in): run `e2e/fixtures/fake-local-responses.mjs`, a
Responses API server with known prefill and decode rates that streams reasoning and
answer token by token and logs each request's truth. Point an isolated `CODEX_HOME`
at it (`wire_api = "responses"`, `env_key`), start an isolated Supervisor without the
fake runtime, prompt a Codex thread and compare `generationSpeed` with the log. At
3000/40, 800/150 and 20000/15 tok/s (prefill/decode) decode stayed within 1%; prefill
within 2%, except about 10% at 20000 tok/s, where the harness's ~40 ms request
overhead is a tenth of the wait.

Targeted checks:

```sh
cargo test -p pockymoe-runtime service::generation --lib
cargo test -p pockymoe-runtime gpt_61_sol --lib
cargo test -p pockymoe-runtime --test generation_speed
cargo test -p pockymoe-runtime acp::claude_usage --lib
```

A real Claude check uses an independent database/workspace/session and the
advertised Haiku model. It verifies positive speed during the first tool wait,
then checks the final persisted usage. It never restarts the host Supervisor:

```sh
cargo test -p pockymoe-runtime --test claude_usage_live -- --ignored --nocapture
```

The real-token browser acceptance is opt-in. Copy credentials/config into a new
isolated Codex home with owner-only permissions; do not print or commit them.
Use independent database/workspace paths and ports, then run only:

```sh
E2E_REAL_CODEX=1 E2E_CODEX_HOME=/absolute/isolated/codex-home \
E2E_API_PORT=19987 E2E_WEB_PORT=16273 \
E2E_DATABASE_URL=.local/token-speed.sqlite \
E2E_WORKSPACE_ROOT=.local/token-speed-workspaces \
pnpm exec playwright test e2e/token-speed.spec.ts --project=desktop-chromium
```

The scenario uses exactly `gpt-6.1-sol`, checks the live footer during a real tool
wait, verifies all price categories and completed speed, and reloads at desktop
and phone widths. It never touches an active device Supervisor or relay.

## Writes while a turn runs

The timing lives inside the turn's usage record, which also holds every model
request of the turn and can reach hundreds of kilobytes. While the turn runs the
timing is kept in memory and sent to viewers from there
(`thread.turn.token.updated`, on tool events and every two seconds); the record
itself is rewritten at most every 20 seconds, on each usage report, and once
more with the final timing when the turn's tracking ends. A Supervisor that
stops in between loses at most that interval of timing, never usage.
