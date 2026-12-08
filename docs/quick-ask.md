# Quick ask

A quick ask ("Ask aside", 「顺便问」) answers a side question from a thread's
current context, like Claude Code's `/btw`. The harness gives one answer and
uses no tools. Nothing is added to the thread. The thread may be running a
turn, and that turn is not interrupted.

The answer reads the thread's cached prompt, so it costs about the question and
the answer rather than the whole conversation. For a conversation that goes on,
use a [side chat](side-chats.md).

## Where it is offered

Only the device's owner can use a quick ask. The thread's harness must be able
to do it, and the harness reports that per thread as `controls.quickAsk` in
`GET /api/threads/{id}/capabilities`:

| Harness | Offered when |
| --- | --- |
| Claude Code (native) | Always. |
| Codex (native) | The Codex the Supervisor starts is 0.169 or later (`thread/sample`). |
| DeepSeek Harness | Its bridge can fork sessions (`features.fork`). |
| Other ACP agents | Never. |

Where it is not offered, its entry does not show. There is no fallback path.

## Conversations

A thread can have several asides ("conversations"), managed like terminals.
The device keeps them per thread for its owner (migration 40,
`quick_ask_conversations` and `quick_ask_exchanges`), so they survive
switching threads, reloads and other devices.

- They are **not** part of the thread: not in its turns, history, search,
  exports or context, and a share or a peer never sees them (the API is owner
  only and `thread.quickAsk.*` events go to the owner only). Deleting the
  thread deletes them, and stops any answer being written.
- Each conversation replays its own earlier answered exchanges, the latest 20
  (`quick_ask::MAX_HISTORY`), after the thread's context with each follow-up.
- A conversation is answered by the thread's harness, model and effort; there
  is no per-conversation choice. Another model would not read the thread's
  cached prompt, which is the point of an aside.
- One answer is written at a time per conversation; another conversation can
  answer at the same time.
- **The pill rule.** 「顺便问」 on a selection sends the passage to the
  conversation on screen while the panel is open; with the panel closed it
  starts a new conversation. Reopening without a passage (the chip, the phone
  tools entry) shows the conversation last on screen.

## In the Web

- **Entry point.** Select text in a reply. The selection pill offers
  「添加到对话｜顺便问」 ("Add to chat | Ask aside"), and Ask aside opens with the
  passage quoted (`ThreadDetailUiAdapter.quickAsk` →
  `QuoteScope.onQuickAsk`). Where quick ask is not offered (including a
  Supervisor without `controls.quickAskConversations`), the pill has only its
  first part and no other entry shows.
- **Desktop panel.** A compact panel sits beside the conversation, at the right
  of its column just above the composer, so the thread stays readable.
- **Reopen chip.** While the panel is closed and the thread has asides, a small
  chip sits left of the turn navigation above the composer (the composer's
  `navSlot`, `components/QuickAskChip.tsx`). It shows the number of asides and
  a status mark: answering, a failure, or an answer not read yet.
- **Phone.** The panel is a bottom sheet. Its entry is 「顺便问」 in the thread
  tools (and so in the dock's ⋯ sheet); the tools toggle and ⋯ carry the same
  status mark, so the dock itself stays as it is.
- **Tabs.** With at least one conversation the panel shows tabs: a status mark
  per tab, × to close (it asks first when the conversation has content), + for
  a new one. The ⋯ menu, a right click or a long press on a tab offers
  Rename, Continue in side chat, Close and Clear all. A new conversation is a
  draft until its first question.
- **Answers stream** with a still status mark and what is happening
  (Starting…, Thinking…, then the text), and Stop. A stopped answer keeps what
  was written and offers Retry. Codex's `thread/sample` returns the answer
  whole, so a Codex answer shows Thinking… until it arrives.
- **Footer.** Each answer says what answered it, like a turn's footer: the
  harness, model, effort, `via <upstream>` when a saved upstream connection
  served it, the time, and the cached share of its prompt. Hovering shows the
  token counts.
- **Errors.** A failed answer keeps its place with a readable reason
  (`errorClass`) and the harness's own words in an `ErrorMark`, with Retry.
  When the model reached for a tool instead of answering, the panel says so and
  points to a side chat.
- **Continue in side chat.** This creates a side chat with the conversation's
  answered exchanges (`quickAsks` in `POST /api/threads/{id}/side-chats`).
  They become the side chat's first turns and are carried in its instruction,
  so the harness knows them. Once the side chat exists the aside is deleted;
  it goes on there.

## API

All owner only (`grants::owner_only`). JSON is camelCase.

| Call | Does |
| --- | --- |
| `GET /api/threads/{id}/quick-asks` | `{conversations: [...]}`, oldest first, each with its exchanges. |
| `POST /api/threads/{id}/quick-asks` | A new conversation: `{title?, ask?: {text, question?, quote?}}`; with `ask` its first question starts answering. |
| `PATCH /api/threads/{id}/quick-asks/{conversation}` | `{title}` renames; `null` clears the name. |
| `DELETE /api/threads/{id}/quick-asks/{conversation}` | Deletes it, stopping an answer being written. |
| `DELETE /api/threads/{id}/quick-asks` | Deletes all of the thread's asides. |
| `POST .../{conversation}/ask` | Asks a follow-up; `409`-style `conflict` while that conversation is answering. |
| `POST .../{conversation}/exchanges/{exchange}/stop` | Stops it (`204`). |
| `POST .../{conversation}/exchanges/{exchange}/retry` | Asks a failed or stopped exchange again. |

`text` is what the person typed, `question` the text as sent (the quote and
the text, `<pockymoe-quotes>` format), and `quote` the passage for display.

The asking calls return the exchange at once with `status: "answering"`; the
answer arrives over the realtime channel (`/ws`, through the relay too):

- `thread.quickAsk.delta` `{conversationId, exchangeId, seq, delta}`: a piece
  of the answer, batched every 60 ms, in `seq` order from 1. An exchange read
  while answering carries the text so far and its `streamSeq`, so a client
  that missed pieces reads the list and continues from there.
- `thread.quickAsk.updated` `{reason: "exchange", conversationId, exchange}`
  when an exchange starts, changes phase (`starting`, `thinking`, `writing`) or
  finishes; `conversation`, `removed` or `cleared` mean read the list again.

An exchange is `answering`, `answered`, `stopped` or `failed`. A failure has
`error` (the reason, in the harness's own words where it gave some) and
`errorClass`: `model` (the model service returned an error), `timeout`,
`start`, `harness_unavailable`, `harness_exited`, `no_request`,
`unsupported`, `interrupted` (the Supervisor restarted while it answered) or
`other`. `meta` has `harness`, `model`, `effort`, `upstream`, `method`,
`usage` (`inputTokens` counts every prompt token, cached or not),
`refusedTools`, `parentRunning`, `seconds`, `readySeconds` and
`firstTextSeconds`.

`POST /api/threads/{id}/quick-ask` (one answer, nothing kept, `history` sent
by the caller) remains for older clients.

## Tracing

Every quick ask logs one line on target `pockymoe_runtime::service::quick_ask`:
`quick ask finished` (info) with thread, exchange, harness, model, upstream,
method, status, `ready_ms`, `first_text_ms`, `total_ms`, input, cached and
output tokens and refused tools; or `quick ask failed` (warn) with
`error_class` and the first 300 characters of the error. Loading a thread's
harness session first logs `load_ms`; with `RUST_LOG` at debug the Claude,
Codex and DSH paths log their own spawn, fork and ready times.

## How each harness is asked

The question is the only new content and comes last. It is wrapped in a short
instruction, with the earlier exchanges of the aside placed before it
(`pockymoe_runtime::quick_ask::prompt`). Everything before it is the thread's
own prompt, which the provider has cached. An instruction in the system prompt
or a developer message would sit early and change that prefix.

**Native Claude.** Pockymoe starts a short-lived `claude` process with the
thread's own command line: model, effort, permission mode and MCP servers. It
resumes the session as an unsaved fork:
`--resume <session> --fork-session --no-session-persistence --max-turns 1`.

- Claude records the system prompt per conversation and sends that record on
  resume, so the request repeats the thread's system prompt, tool list and
  messages.
- Tools stay on the wire and are refused by a `PreToolUse` hook and the
  permission callback. Removing them (`--tools ""`, `--disallowedTools`)
  changes the tool block and misses the cache.
- A running thread is read from its session file up to the tool call in
  progress, which the fork sees as interrupted.

**Native Codex.** The thread's loaded app-server answers `thread/sample` (Codex
0.169 or later). The Supervisor loads an unloaded thread first, as a turn
would.

- The answer comes from the thread's exact prompt: the same instructions,
  tools, history and `prompt_cache_key`, plus the question.
- Nothing is recorded, and it works during a turn (`allowInProgressTurn`).
- When the model reaches for a tool, there is no text.
- It is a plain request on the session's process and sends no notifications,
  so a running turn is not disturbed.

**DeepSeek Harness.** The bridge forks the session at its last finished turn.
A running turn is left out and goes on. A DSH process of its own then answers
one hidden prompt on the fork, stopping at the first tool call. Afterwards the
fork's session directory is removed (`$DSH_HOME/sessions/<project>/<id>`). The
fork's request repeats the session's own prompt.

Nothing is written to the thread, its turns, its search index or the
harness's session store.

## Measurements

Measured on 2026-12-08 on an isolated lab Supervisor with this code, each
right after a turn of the thread:

- Claude Code 2.1.333 on Haiku.
- Codex 0.169 on gpt-6.1-sol, low effort.
- DeepSeek Harness 0.2.1-rc.2 on DeepSeek V4.1 Flash, and on gpt-6.2-sol
  through a Chat Completions gateway.

The cached share of the quick ask's prompt, and when the answer showed:

| Harness | First ask | Follow-up | Ready | First text | Done |
| --- | --- | --- | --- | --- | --- |
| Claude | 99.5% of ~42.6k | 99.3% | 0.22–0.24 s | 1.2–1.6 s | 1.2–1.7 s |
| Codex | 99.0% of ~25.6k | 99.4% | 0–0.01 s | (whole answer) | 2.0–2.5 s |
| DSH, DeepSeek | 97.6% of ~18.1k | 90.3% | 1.4–1.5 s | 3.6–3.7 s | 3.9–4.0 s |
| DSH, gpt-6.2-sol | 86.6% of ~14.8k | 89.9% | 1.4–1.9 s | 2.7–4.3 s | 3.0–4.7 s |

The asking call returns in 5–26 ms; Stop ends an answer at once and keeps
what was written. Earlier rounds (2026-12-06) measured the same shares for an
idle and a running thread and showed the thread's next turn still cached.

- **DeepSeek.** Its cache is best effort: in earlier rounds one follow-up hit
  only the fixed instructions although its prefix was byte-identical.
- **gpt-6.2-sol gateway.** DSH sends no `prompt_cache_key` on Chat
  Completions, so an OpenAI-backed gateway caches by prefix routing alone. The
  thread's own turns miss there now and then too.
- **Pasting the transcript.** A new conversation with the transcript pasted in
  caches only the harness's fixed instructions: Claude 34%, Codex 15%, DSH
  0–13%.

### Why asides were slow or failed before

- **Through the Relay, a long answer failed.** The first version waited for
  the whole answer inside one request, and the Relay gives a device 30 seconds
  to answer a request (`forward_device`). On a thread with a large model at
  high effort an aside often takes longer, so it failed with "device did not
  respond" after showing only a spinner. The ask now returns at once and the
  answer streams over the realtime channel, which has no such limit.
- **Nothing showed until the end.** Answers now stream. DeepSeek Harness sent
  its whole answer at the end because the ACP mapper finishes the message item
  only when the turn ends; its text pieces are now streamed by item.
- **DeepSeek Harness pays for a process per ask.** Every aside forks the
  session and loads the fork in a DSH process of its own: 1.4–1.9 s before
  the request leaves, and 1.5–1.7 s more for the thread's own session on the
  first ask after the Supervisor restarts. This is most of the gap to Claude
  and Codex.
- **Claude and Codex are model time.** Claude starts and initializes in about
  0.2 s, and a 466 MB session file still sends its request within a second.
  Codex is ready in milliseconds once the thread is loaded (0.18 s to load it
  after a restart); `thread/sample` returns the answer whole, so its time is
  the model's.
- **Errors said nothing.** A failure now keeps the harness's own words (for
  Claude the API error from its result) and a class. A Codex sample that read
  the thread while its latest turn changed is asked once more.

## Follow-up

- **A warm DSH process.** Keeping a DSH process ready for the next fork would
  save the 1.4–1.9 s per ask. It needs changes to how the Supervisor holds one
  ACP process per session and its lifecycle lock, so it is left for later.

DSH gives OpenAI-style upstreams a `prompt_cache_key` only for `api.openai.com`
or when long cache retention is configured. The key is the session id, so a
fork would get a key of its own. Inheriting the parent's key needs a change in
DSH (pi-ai's `openai-completions`), not a route setting.
