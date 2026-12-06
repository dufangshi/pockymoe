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

## In the Web

- **Entry point.** Select text in a reply. The selection pill offers
  「添加到对话｜顺便问」 ("Add to chat | Ask aside"), and Ask aside opens with the
  passage quoted (`ThreadDetailUiAdapter.quickAsk` →
  `QuoteScope.onQuickAsk`). Where quick ask is not offered, the pill has only
  its first part. Side chats are started from the thread tools' side chats
  control.
- **Desktop panel.** A compact panel sits beside the conversation, at the right
  of its column just above the composer, so the thread stays readable.
- **Phone sheet.** On a phone the panel is a bottom sheet
  (`components/QuickAskPanel.tsx`).
- **The panel.** It shows the passage, then the questions and answers with copy
  buttons. A follow-up field sits at the bottom, and Esc closes the panel.
- **Errors.** A failed ask keeps its place with an `ErrorMark` and Retry. When
  the model reached for a tool instead of answering, the panel says so and
  points to a side chat.
- **Follow-ups.** The earlier exchanges of the aside are sent again with each
  follow-up, the latest 20, after the thread's context. They live in the page
  for that thread only, and leaving the thread forgets them.
- **Continue in side chat.** This creates a side chat with the exchanges
  (`quickAsks` in `POST /api/threads/{id}/side-chats`). They become the side
  chat's first turns and are carried in its instruction, so the harness knows
  them.

## API

`POST /api/threads/{id}/quick-ask` takes this body:

```json
{"question": "...", "history": [{"question": "...", "answer": "..."}]}
```

It is owner only (`grants::owner_only`). `history` is this aside's earlier
exchanges, oldest first. The response:

```json
{"answer": "...", "method": "codex-thread-sample", "agentId": "codex", "model": "gpt-6.1-sol",
 "parentRunning": false, "refusedTools": 0, "seconds": 1.98,
 "usage": {"requests": 1, "inputTokens": 25372, "cachedInputTokens": 25088,
           "cacheWriteInputTokens": 0, "outputTokens": 18}}
```

- `inputTokens` counts every prompt token, cached or not.
- `refusedTools` counts tool calls the model tried. When it is above zero, the
  answer may be empty.
- Without a harness session or the capability, the call fails with
  `unsupported_quick_ask`.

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

Measured on 2026-12-06 on an isolated lab Supervisor with this code:

- Claude Code 2.1.333 on Haiku.
- Codex 0.169 on gpt-6.1-sol, low effort.
- DeepSeek Harness 0.2.1-rc.2 on DeepSeek V4.1 Flash, and on gpt-6.2-sol
  through a Chat Completions gateway.

The table shows the cached share of the quick ask's prompt:

| Harness | Idle thread | Follow-up | Running thread | Thread's next turn |
| --- | --- | --- | --- | --- |
| Claude | 98% of ~42.6k | 98% | 98% | still cached |
| Codex | 99% of ~25.4k | 99% | 99% | still cached |
| DSH, DeepSeek | 97% of ~17.7k | 48% (see below) | 97% | still cached |
| DSH, gpt-6.2-sol | 88% of ~14.5k | 88% | 88% | still cached |

- **Measured earlier.** In earlier rounds a second ask a minute later stayed
  cached the same way, and DeepSeek served 95–96% on every fork. One DeepSeek
  follow-up hit only the fixed instructions, although its prefix was
  byte-identical: DeepSeek's cache is best effort.
- **gpt-6.2-sol gateway.** DSH sends no `prompt_cache_key` on Chat
  Completions, so an OpenAI-backed gateway caches by prefix routing alone. The
  thread's own turns miss there now and then too.
- **Pasting the transcript.** A new conversation with the transcript pasted in
  caches only the harness's fixed instructions: Claude 34%, Codex 15%, DSH
  0–13%.

## Follow-up

DSH gives OpenAI-style upstreams a `prompt_cache_key` only for `api.openai.com`
or when long cache retention is configured. The key is the session id, so a
fork would get a key of its own. Inheriting the parent's key needs a change in
DSH (pi-ai's `openai-completions`), not a route setting.
