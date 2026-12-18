# ACP slash commands, forks and Grok usage

The Rust runtime keeps ACP as the conversation transport. Harness adapters fill
capability and command differences; the Node supervisor is not needed.

## Session toolbox

`available_commands_update` can arrive before `session/new` or `session/load`
returns, and can change between prompts. The ACP multiplexer stores the latest
list by process ID and raw session ID, independently of the running turn.
`GET /api/threads/{id}/capabilities` returns that session's negotiated capabilities
and toolbox. The page refreshes this snapshot after the thread's turn and
connection events and shortly after the session opens
([web-live-updates.md](web-live-updates.md)).
Native slash commands remain ACP prompts; product actions such as fork use their
structured HTTP action. A command advertised by one session does not enable it
in another session or in the provider's default capabilities.

Individual `/$skill` invocations are excluded from the toolbox in both the
adapter and the shared UI (including responses from older supervisors). Skills
remain callable in prompts. Fork entries also require the host to provide an
authorized action handler. Fork errors remain visible in the menu for retry,
and navigating between fork panels cannot clear an in-flight operation lock.

## Fork support

| Harness | Latest fork | Selected completed turn | Transport |
| --- | --- | --- | --- |
| Codex | Yes | Yes | Native Codex app-server in a short-lived process |
| Claude Code | Yes | Yes (claude-agent-acp 0.86.0+) | Standard ACP `session/fork`; a historical fork adds a fork point to `_meta` |
| DeepSeek Harness | Yes | Yes (Web console composition) | DSH's own seeded fork through the in-process bridge |
| Antigravity | Yes (`agy` 1.5.15+) | Yes (`agy` 1.5.15+) | Online SQLite snapshot of `conversations/<id>.db`, then ACP `session/load` (prefers native `session/fork` if advertised) |
| Grok Build | Yes | No | `_x.ai/session/fork`, then ACP `session/load` |

Codex ACP currently does not implement `session/fork`. Pockymoe starts a
short-lived native Codex app-server to read the stored source history and fork it.
For a historical fork, it uses `thread/turns/list` to find the selected native
`lastTurnId`. Both fork paths pass `excludeTurns: true` to `thread/fork`. Codex
persists the inherited history and returns thread metadata, including the new
thread ID. The helper exits before ACP loads the fork.
Prompt, load, cancel and conversation events still use ACP.

claude-agent-acp resolves a fork point given as
`_meta.jetbrains.air.fork = {version: 1, messageId, messageFingerprint, messageOccurrence}`
(its JetBrains AIR extension) and forks the transcript through that message.
Pockymoe sends the selected turn's last reply: its Claude message id, recorded
as `nativeMessageId` on replies streamed since this change, otherwise a
`sha256:` fingerprint of the reply text and how many replies with that text came
up to it. Older adapters would ignore the point and fork the latest turn, so
`forkAt` needs the adapter to report version 0.86.0 or later in `agentInfo`.

DSH's ACP profile has no fork, and it resumes only sessions without a parent
link, which DSH's own session controller sets on its forks. The bridge therefore
seeds a new root session from an exact prefix of the source's event log (DSH's
`buildForkSeed`), the same cut the controller uses. Pockymoe turns are DSH turns
that carry a user message, so a historical fork drops that many of the latest
user turns; goal continuations, compaction and restart context count for
nothing. DSH lets one process write a session, and the new session starts in the
source's process. The bridge closes it there, and the Supervisor then releases
the source's process (the source loads again on its next use), so the fork opens
in its own process. `forkAt` needs DSH's composed process (agents and session
query); the bridge reports it in its `hello` features.

An unsuccessful or unfinished request may have no closed DSH user turn. If the
thread needs recovery, or the selected turn or the suffix being removed includes
a failed, interrupted or unconfirmed turn, a normal fork instead copies the saved
conversation through the selected turn. This needs no live source session. The
new thread starts independently with a bounded text handoff on its next prompt,
not DSH's internal state. Unconfirmed copies are interrupted; the original turn
and any queued messages belong only to the source.

`agy acp` (verified on 1.5.20) exposes `session/load` and `session/resume`, not
`session/fork`. For `agy` 1.5.15 or newer advertising `session/load` or
`session/resume` (the release that fixed `session/load` history replay
completion), Pockymoe snapshots the source conversation's WAL-mode SQLite store
(`<app-data-dir>/conversations/<uuid>.db`) read-only via SQLite's online backup
API into an atomic staging file, validates the schema and `step_format = 0`,
rewrites the 36-byte `cascade_id` and `trajectory_id` UUIDs in place, copies
`brain/<uuid>` artifacts (excluding `.system_generated/logs` and symlinks), and
leaves the source `agy acp` process running while the fork loads independently
via `session/load` on first use. For a selected-turn fork, Pockymoe resolves the
cutoff step by matching the turn's final `PLANNER_RESPONSE` text and occurrence
(falling back to grouping `USER_INPUT` steps by distinct `execution_id` so
mid-turn concurrent steers stay inside their turn), deletes later steps, and
filters and compacts `gen_metadata` and `executor_metadata` to match. Shared
index files (`conversation_summaries.db`, `jetbox_summaries_proto.pb`) are left
untouched for `agy` to update itself. Older `agy` versions keep `fork` and
`forkAt` disabled and return an `unsupported_fork` reason if called directly; if
a future `agy` release advertises native ACP `session/fork`, latest-thread forks
use it directly.

Fork and prompt take an exclusive operation lock on the source session. Forks
inherit product settings, receive a new provider session ID and local thread,
and can be loaded after a supervisor restart. `forkAt` is advertised separately
from latest fork; Grok and older Claude or Antigravity adapters do not show a
historical-fork action they cannot perform.

## Fork from a reply

Where `forkAt` is advertised, the last reply of each completed turn has a fork
icon beside its copy button. It appears with copy (desktop hover, keyboard focus,
a tap on the reply on touch screens). It asks for confirmation, then forks at that
turn and opens the new thread; a failure stays on the icon with its reason. The
icon is hidden while the thread runs, for shared users who cannot control the
thread, and in host-scoped views. These forks share the workspace directory, as native conversation
forks do; they do not create a Git worktree.

## Side chats

A [side chat](side-chats.md) is a fork made beside a thread, also while it runs.
`Supervisor::fork_thread_snapshot` with `while_running` forks a running thread
at its last finished turn without stopping it: native Codex forks through its
app-server and rolls the copy back past the turn in progress; native Claude
forks at that turn's last reply in a new process (`--fork-session
--resume-session-at`), which reads a finished prefix of the session file, so it
does not wait for the turn's operation lock. An ACP session refuses while a turn
runs, and the side chat then hands the conversation over as text.

## Grok token costs

Grok reports live response usage through `_x.ai/session_notification`; saved
history uses `_x.ai/session/update`. Its adapter converts both to the common
usage representation. Live response deltas include cache reads in canonical
input totals. Final turn usage already includes those reads and replaces the
accumulated snapshot, so it is not billed twice. Reasoning remains part of output
tokens. Subscription allowance (`_x.ai/billing`, the 7d badge) is separate.

When old Grok turns have no usage, the history reader matches completed native
updates to local turns by prompt and timestamp and persists the missing usage.
Incomplete JSONL records are ignored. Cost estimates use the existing model
pricing catalog and its user overrides; native logs must still be available.

## Verification

Rust tests cover protocol mapping, usage normalization, history recovery, command
updates, HTTP actions and capability access.

After `cargo build -p pockymoe`, `node scripts/verify-acp-forks.mjs` runs real
harnesses against an isolated database. It verifies inherited context, parent
isolation, Codex historical boundaries, restart continuation and Grok usage
backfill. It requires installed/authenticated harnesses and makes small real
model requests. `FORK_TEST_AGENTS=codex,claude,grok` selects the harnesses and
`FORK_TEST_PORT` overrides the test port. Evidence is saved under `.local/`.
For DSH without model keys, the scripted provider (`e2e/fixtures/dsh-scripted-llm.mjs`)
answers `HISTORY?` with the earlier user texts it was sent, which shows what a
fork kept.
