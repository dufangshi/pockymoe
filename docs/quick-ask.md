# Quick ask (experimental)

A quick ask answers one side question from a thread's current context, like
Claude Code's `/btw`: one response, no tools, nothing saved into the thread,
and the thread may be running a turn. It exists to measure whether such a
question can reuse the thread's prompt cache, so that it costs about the
question and the answer rather than the whole conversation. There is no Web
or CLI control yet. For a conversation that continues, use a
[side chat](side-chats.md).

## API

`POST /api/threads/{id}/quick-ask` with `{"question": "..."}`. Owner only
(`grants::owner_only`). The response:

```json
{"answer": "...", "method": "codex-thread-sample", "agentId": "codex", "model": "gpt-6.1-sol",
 "parentRunning": false, "refusedTools": 0, "seconds": 1.98,
 "usage": {"requests": 1, "inputTokens": 25372, "cachedInputTokens": 25088,
           "cacheWriteInputTokens": 0, "outputTokens": 18}}
```

`inputTokens` counts every prompt token, cached or not. `refusedTools` counts
tool calls the model tried and was refused. A thread without a harness
session, and harnesses other than native Claude and native Codex, answer
`unsupported_quick_ask`.

## How each harness is asked

The question is the only new content and comes last, wrapped in a short
instruction (`pockymoe_runtime::quick_ask::wrap`): everything before it is the
thread's own prompt, which the provider has cached. An instruction in the
system prompt or a developer message would sit early and change that prefix.

- **Native Claude.** A short-lived `claude` process with the thread's own
  command line (model, effort, permission mode, MCP servers), resumed as an
  unsaved fork: `--resume <session> --fork-session --no-session-persistence
  --max-turns 1`. Claude records the system prompt per conversation and sends
  the record on resume, so the request repeats the thread's system prompt,
  tool list and messages. Tools stay on the wire and are refused by a
  `PreToolUse` hook and the permission callback: removing them (`--tools ""`,
  `--disallowedTools`) changes the tool block and misses the cache. A running
  thread is read from its session file up to the call in progress, which the
  fork sees as interrupted.
- **Native Codex.** The thread's loaded app-server answers `thread/sample`:
  one response from the thread's exact prompt (same instructions, tools,
  history and `prompt_cache_key`) plus the question, recorded nowhere,
  allowed during a turn (`allowInProgressTurn`), and with no text when the
  model reaches for a tool. An unloaded thread is loaded first, as for a
  turn. A Codex release without `thread/sample` (0.154) gets an ephemeral
  `thread/fork` in a separate app-server instead, which keeps the history
  but not the prefix: ephemeral threads have no goal tools, so only the base
  instructions are cached.

Nothing is written to the thread, its turns, its search index or the
harness's session store.

## Measurements

Measured on 2026-12-06 on an isolated lab Supervisor: Claude Code 2.1.333 on
Haiku and Codex 0.169 on gpt-6.1-sol (low) through this endpoint, DSH
0.2.1-rc.2 through its existing side-chat fork with the same wrapped question.
Cached share of the quick ask's prompt:

| Harness | Idle thread | A minute later | Running thread | Thread's next turn |
| --- | --- | --- | --- | --- |
| Claude | 97–98% of ~42k | 96–98% | 95–98% | still cached |
| Codex | 99% of ~25k | 99% | 99% | still cached |
| DSH, DeepSeek V4.1 Flash | 95% of ~19k | 96% | text handoff: fixed instructions only | still cached |
| DSH, gpt-6.2-sol via a Chat Completions gateway | 86% in 6 of 7 asks | | text handoff | still cached |

DSH sends no `prompt_cache_key` on Chat Completions, so an OpenAI-backed
gateway caches by prefix routing alone: one fork and some of the thread's own
turns missed although their prefix was byte-identical. A new conversation with
the transcript pasted in caches only the harness's fixed instructions (Claude
34%, Codex 15%, DSH 0–13%).
