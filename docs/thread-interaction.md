# Thread interaction

The `pockymoe` CLI can create peer threads, send prompts, inspect runtime state, and progressively read stored conversations. These operations use the Supervisor's threads, prompt queue, turns and history items. The [worktree manager](worktrees.md) also records working copies and their associations with existing threads.

## Commands

Run `pockymoe --help` for everyday commands. `pockymoe help extra` lists
specialized tools and `pockymoe help admin` lists configuration and service
commands. These indexes work offline. Use `-h` for common options, `--help`
for full instructions or `pockymoe help thread create` for a specific operation.
Older guide topics point to this help. See the [retired adapters](../crates/cli/archive/README.md)
for removed CLI entry points.

```sh
pockymoe skill
pockymoe thread status
pockymoe worktree current
pockymoe worktree list
pockymoe thread list --children
pockymoe thread list --workspace WORKSPACE_ID
pockymoe thread status THREAD_ID
pockymoe thread delete CHILD_THREAD_ID
pockymoe thread queue CHILD
pockymoe thread unqueue CHILD MESSAGE_ID
pockymoe thread stop CHILD --clear-queue --reason "wrong branch"
pockymoe thread capabilities --view agents
pockymoe thread capabilities --view models --agent grok
pockymoe thread create --agent grok \
  --model grok-4.6 --reasoning-effort xhigh --title helper
pockymoe thread create --name tests "Fix the flaky auth test"
pockymoe thread create --name docs --worktree - < brief.md
pockymoe thread create --template 研究者 --count 5
pockymoe thread create --template 研究者 --tasks-file tasks.json
pockymoe thread create --agent acp:claude --title helper   # claude runs natively; acp:claude uses its ACP adapter
pockymoe thread send THREAD_ID "The dataset is uploaded"
pockymoe thread send THREAD_ID --task - --notify-on-complete < task.txt
pockymoe thread send CHILD --task - --retry-failed < retry.txt
pockymoe thread send CHILD --now "Use the 2026 sample; the old data is wrong"
pockymoe thread send CHILD --in-reply-to QUESTION_ID "Leave out refunded orders"
pockymoe thread ask parent "May I use the staging key?"
pockymoe inbox wait --in-reply-to QUESTION_ID
pockymoe inbox wait --from-thread DEVICE/THREAD_ID --kind result --kind question --wake
pockymoe model list
pockymoe model call CONNECTION "question" --model MODEL
pockymoe transcript THREAD_ID --view summary
pockymoe transcript THREAD_ID --view summary --before-turn TURN_ID --limit 10
pockymoe transcript THREAD_ID
pockymoe transcript THREAD_ID --limit 5 --before-turn TURN_ID
pockymoe transcript THREAD_ID --turn TURN_ID
pockymoe transcript THREAD_ID --turn TURN_ID --view overview
pockymoe transcript THREAD_ID --turn TURN_ID --item ITEM_ID
pockymoe transcript THREAD_ID --turn TURN_ID --item ITEM_ID --raw
```

`model` calls model APIs through the saved connections the owner opened to agents, without their keys; see [upstream connections](upstream-connections.md#agent-access).

`thread create [TASK]` starts the new thread on TASK (`-` reads stdin); without one the thread stays idle. The first message has no timing to choose, since a new thread has nothing to interrupt: it is queued and starts at once. An empty TASK is refused before anything is created. The earlier form (`--text` / `--text-file` with `--kind`, `--subject`, `--delivery`, `--now`, `--after-turn`, `--in-reply-to`, `--interrupt-reason`, `--topic-key`, `--retry-failed`, and `--provider`) keeps its behavior but is no longer shown in help; its message options cannot be combined with TASK, `--count` or `--tasks-file`. `-h` shows the everyday options, `--help` all current ones. Without a managed caller, specify `--workspace`. Creation defaults to the caller's workspace, not its history or approval settings. New CLI threads use full access (`yolo`); there is no approval flag or template field. Existing threads and non-CLI creation are unchanged.

### Device templates and harness discovery

```sh
pockymoe thread capabilities --agent deepseek
pockymoe thread capabilities --view modes --agent deepseek
pockymoe thread template create 研究者 --description 'Compare sources' --agent deepseek --model "$MODEL_ID" --reasoning-effort high --run-mode "$MODE_ID" --prompt-file instructions.md
pockymoe thread template update 研究者 --description 'Compare sources and cite them' --clear reasoning-effort
pockymoe thread template sync 研究者 --device 工作站
pockymoe thread template list
pockymoe thread create --template 研究者 --name research-1 - < brief.txt
```

The CLI and **Settings → Templates** share one Supervisor database. A template stores a name, a one-line description, a preset prompt, the agent key, model, optional effort and optional DSH mode. Names are unique on that device (at most 80 characters, not restricted to ASCII) and separate from the thread title and lineage name. Use either a template or explicit settings / a file role (`runMode` is supported in role front matter). Changing, syncing or deleting a template never changes existing threads. Other devices can list a device's templates and create from them, not edit them.

**Editing.** `thread template update NAME` changes only the settings given. `--clear FIELD` removes `description`, `prompt`, `reasoning-effort` or `run-mode`, or returns `model` to `default`; an empty value is refused instead of read as a removal. `--rename` keeps the template's identity. Every template has a `revision` that grows with each change. `--revision N` refuses the change if the template moved on; the Web always sends the revision it loaded. A stale one is a `409` that writes nothing.

**Preset prompt.** `--prompt` or `--prompt-file` (`-` reads standard input), at most 16,000 characters. The harness reads it once, ahead of the thread's first task, marked as template instructions; the conversation and `transcript` show only the task. The description is never sent.

- Creating an idle thread stages the prompt and starts nothing. It goes with the first prompt that starts work, whoever sends it. Harness commands (`/compact`, `/goal …`) leave it for the next one.
- The thread keeps the revision it was created from (`templateRevision` in the receipt), whatever happens to the template later.
- A retry carries it again only if the first turn was rewound or failed before the harness answered. A usage limit does not repeat it.
- A fork made before the first task keeps it pending. A switch to another harness carries delivered instructions in the handoff, shortened if they exceed half its budget.

**Sync** copies templates one way, from another of your online devices to this one, when you ask: `thread template sync NAME… --device DEVICE` (or `--all`), or **Sync from another device** in the Web. It is not a subscription. It copies no sign-ins, models, plugins or connections.

- A copy is recognised by its source device and template ID, so renaming either side is safe and repeating the sync updates it.
- An unrelated template with the same name is kept: the copy becomes `研究者（工作站）`, then `研究者（工作站 2）` and so on.
- If only the source changed, the copy is updated. If only this device changed it, the copy is kept (`keptLocal`) and the differences are reported. If both changed, nothing is written (`conflict`): the Web shows both versions side by side, the CLI lists them in `failed` and exits 1. `--resolve source` or `--resolve local` decides.

**What the device lacks.** Saving and syncing keep a template this device cannot run, so it can be corrected, and say so: `runnable: false` with `problems`, each naming the `field`, its `value`, whether it is `missing` or `unavailable`, and the `available` choices. `runnable: null` means the check did not finish. Creating a thread checks again and refuses with `template_unavailable` (HTTP 400) before anything is created; harness, model, effort and DSH mode (including plugin modes) are never replaced by a default. Creation resolves `--template` on the target device, not the caller's; `thread template list --device DEVICE` shows what it has.

Templates are kept under `template-record:ID` in the Supervisor's `kv` table. Rows from before revisions (`thread-template:NAME`) are copied once and left in place, so an older Supervisor still finds them after a rollback; it does not see later edits.

`thread capabilities` includes the models with input modalities and reasoning levels, effective harness controls, and modes. `thread capabilities --view modes` returns the mode IDs, default, descriptions and availability, including broken plugin modes. Both accept `--workspace` and `--device`. Use `--run-mode ID` with `--agent deepseek` or store it in the template. Creation checks the live mode and its session projection before publishing the thread or sending the task. Unknown, broken or unconfirmed modes fail closed; no default is substituted. Configured creates use a distinct CLI operation so an older Supervisor cannot ignore the requested settings.

A thread credential always creates as itself: the new thread is the caller's child even when `fromThreadId` is omitted (for example an empty `POCKYMOE_THREAD_ID`), a `fromThreadId` naming another thread is refused with `forbidden:`, and a raw `parentThreadId` is replaced by the caller. The machine credential acts for the owner: it may name any thread with `--from`, or none for a top-level thread.

### Creating several threads at once

`--count N` creates N idle threads. `--tasks-file PATH` (`-` for stdin) creates one thread per entry and starts each on its own task; the calling agent writes the file:

```json
[{"name": "r1", "task": "Check the receipts."}, {"name": "r2", "task": "Check approvals."}]
```

A batch has 1 to 20 threads with one device, workspace, template (or harness and model) and set of options. It takes no `--name`, `--title`, `--worktree-branch` or `--detach` beyond a single thread. `name` is optional: a missing one is generated from the harness (`codex-1`). Template names and descriptions never supply thread titles. With `--worktree` every thread has its own checkout.

**Shared problems** (an unreadable or empty file, unknown workspace, template, model or mode, lineage depth, no repository for `--worktree`) refuse the whole batch before anything is created. **A member's problem** is its own: an empty task, an unknown field, an invalid or taken name, no open-thread slot left, a harness that does not start, a refused delivery. Members are created in file order, so the first usable entry keeps a repeated name and the first entries get the remaining slots. The others continue.

The result has one row per entry and, when something failed, exit status 1:

| Field | Meaning |
| --- | --- |
| `requestId`, `reused` | The batch's ID, and whether it existed before this command |
| `complete` | `false`: not every member was tried yet |
| `members[].createStatus` | `created`, `failed`, `pending`, or `unknown` after an interruption |
| `members[].sendStatus` | `none` (idle by request), `accepted`, `failed`, `notSent` (no thread), `skipped`, `unknown`, `pending` |
| `members[].state`, `outcome` | The thread now (`idle`, `queued`, `running`, `blocked`, …, `deleted`). `accepted` only means queued |
| `members[].threadId`, `name`, `title`, `messageId`, `error`, `next` | `next` is what the caller may do about this member |
| `failed[]` | `index`, `name`, `threadId`, `stage` (`input`, `create`, `send`) and `error` |

**Repeating it.** `--request-id ID` makes a create repeatable, for a single TASK too. Without it the CLI generates one, prints it on stderr and keeps it in `~/.remote-codex/pending-batches/` (without the tasks) until the outcome is known. Running the same command again with the ID:

- never creates or sends a member that succeeded again;
- continues an interrupted batch, including after a Supervisor restart;
- retries failed members. A member whose task was refused keeps its thread, and only the task is sent. If that thread was used or closed meanwhile, its task is `skipped`;
- is refused (409) when the input differs. Two commands with equal input but no common ID are two batches.

If no member has been created yet, fix a missing template and retry. Once a member exists, the batch keeps its template revision. After an edit, submit only missing members with a fresh ID. If a used thread has no matching delivery receipt, inspect it before resending. Similar prompts cannot prove delivery. An ID belongs to the calling thread (or the owner, or the calling device and its thread) and is remembered for 30 days after its last use.

**How it works.** The CLI posts one `createBatch` operation (`crates/supervisor/src/thread_batch.rs`): `clientRequestId`, `attempt`, `count` or `members`, and the shared fields of `createConfigured`. The run is a task of its own, so a caller that times out does not cut it short. The Supervisor answers after at most 20 s (`waitSeconds`) with what there is, and the CLI posts the same request again until `complete`. `attempt` identifies one command: its polls only read, a later command also retries. Progress is a KV record, `thread-batch:CALLER:REQUEST_ID`, written before and after each step; it holds a fingerprint of the input, not the tasks. A member's thread ID is recorded before the thread is created, and its message uses the request ID `batch:ID:N`, so an interrupted step is checked before it is repeated. When neither the delivery record nor the thread's prompts prove an interrupted delivery, the member is `unknown` and nothing is sent. Every member goes through the ordinary `createConfigured` and `send` operations and their rules. An older Supervisor or device refuses `createBatch`, and the CLI says so instead of creating threads one by one.

### Detached threads

`thread create --detach` starts an independent thread instead of a delegate. The create call returns at once and the initial prompt is queued as usual, so the new thread starts working while the caller carries on.

- It has no parent and is its own lineage root (`parentThreadId` and `rootThreadId` null, depth 0). It does not count toward the caller's depth limit or the 20 open threads per root, and it is not in the caller's `thread tree`. It is listed as a top-level thread.
- The creator gets no ancestor powers over it: `thread stop`, `thread unqueue`, `thread close` and `thread delete` are refused as for an unrelated thread. It can still be read, waited for and sent work like any thread the caller can reach. Only the person (Web or machine credential) manages it.
- The creator is recorded in `createdByThreadId` (column `threads.created_by_thread_id`, runtime migration 26) for audit. It appears in `thread status`, `thread list` and the thread DTO, and grants nothing.
- The workspace defaults to the creator's; `--workspace` picks another, and [agent isolation](agent-isolation.md) applies as to any create. Like other CLI-created threads it starts with full access.
- `--name` is refused with `--detach`: names are addresses within a lineage and a detached thread starts its own. Use `--title`, and address it by thread id. `--role` and `--worktree` work as for a child; the worktree stays until the thread or the person removes it, since the creator cannot `close --remove-worktree` it.
- Budget: a lineage (the creator's root and every thread under it) may create at most 10 detached threads per rolling hour (`MAX_DETACHED_PER_HOUR`); the next is refused with `conflict:`. A lineage that was itself started with `--detach` cannot detach again (`forbidden:`), so detached threads cannot chain without bound.
- `--notify-on-complete` is optional and delivers the passive result to the creator's inbox, as for any send with a caller.
- `--detach` needs a creator: a managed thread, or `--from ID` with the machine credential. On another device (operation `create` with `detach` and `deviceId`) the new thread is independent in the same way and counts against the same hourly budget; without `detach` it is a delegate there ([Other devices](#other-devices)).

When asked to start a thread or delegate work, use `pockymoe thread create --agent codex "TASK"` (substitute the requested harness). A named harness selects which agent runs the managed child. Use standalone harnesses and native subagents only when the user explicitly requests them. The session preface and Skill carry this guidance.

`thread list --children` lists the caller's direct Pockymoe children across devices with `threadId`, `title`, `name`, `state` and device details when remote. It excludes siblings and grandchildren. Closed children appear with `--all`. A limit is optional, with `total` and `truncated` in the result. If the root device is unreachable, `partial: true` and `error` indicate that the list and count cover only the known part of the tree. Detached threads and harness-internal subagents have no such parent. Use `thread tree` to see the full lineage.

`thread list` lists the threads a person started (lineage roots), each with a count of its agent threads; `--all` lists every thread and `--group ROOT_ID` one root's agent threads. With `--workspace`, it also lists the agent threads that work in that workspace for a conversation started in another one, because there they are top-level. An agent thread folds into its topmost ancestor in its own workspace, so one that works where its root (or an earlier ancestor) works is not listed again. `totalCount` counts the same rows.

`thread send ID TEXT` is passive inbox mail: it starts and interrupts nothing. `--task` assigns work for after the receiver's current turn, `--now` corrects the running one, and `thread ask` waits for an answer ([Sending and asking](#sending-and-asking)). The receiver sees the sender's Pockymoe thread ID and can use the same CLI to reply. `--request-id KEY` makes retries of the same send return the original receipt; reusing a key with different content is rejected. A send receipt does not mean execution has completed.

`--notify-on-complete` is optional per executable send. It requires a caller identity. When that receiving turn ends, the Supervisor stores a passive inbox result with the peer/turn IDs and completed, failed or interrupted status. It does not immediately wake the caller or queue a turn. For several queued tasks on one delegate, use this flag on each send. Inspect both `results` and `threads[].lastTurn` in `thread wait`. Earlier completion notifications retain their text. Local notifications include `turnId` so only a notification for the latest turn can be folded into its closing message. Multiple opted-in messages steered into one turn keep independent subscriptions; cancelling an unconsumed queued prompt removes its subscription.

An agent can explicitly mail usable intermediate batches independently of the automatic turn-end option. Avoid duplicate completion reports, reflexive acknowledgement replies and notifying peers that do not depend on the change. See the bundled skill for handoff and waiting rules.

## Restricted child cleanup

`thread delete ID` requires a managed, identity-bound thread credential and removes
only that caller's direct child. Changing `--from` cannot grant deletion rights.
Local machine credentials continue to support discovery/messaging, but cannot delete
through `/api/cli`. This is a CLI authorization rule, not filesystem isolation of
agents sharing a trusted user account or a restriction on the person's Web API.

Finished or unused idle children can be deleted. Running/recovering children,
nonterminal turns, any queued input, and children with descendants are refused.
Checks and deletion serialize with admission/settlement and commit atomically;
new queued input arriving during harness release is rechecked and retained. There
is no recursive/force deletion. A child's own independently loaded process is
released; shared harness processes are refused to preserve other sessions.

Deleting a helper removes its Pockymoe turns/history/mailbox, revokes its CLI
credential and updates parent/root group counts. Terminal completion results are
delivered to the parent inbox before history removal. Existing result messages,
workspace files, worktrees, branches and native harness logs remain intact.

## Stopping a delegate and its queue

A thread can stop a delegate that is on the wrong path and withdraw the messages it
queued behind that delegate's turn. Steering (`thread send --now`) stays
the first tool; these are for when the delegate does not turn, or corrections are
only piling up in its queue.

- `thread stop ID [--reason TEXT] [--clear-queue]` interrupts a running turn or
  one whose backend status is still being confirmed, the
  same way the Stop button does. With `--clear-queue` the caller's waiting messages
  are withdrawn first. The receipt has `stopped`, `stoppedTurnId`, `status`,
  `removed`, `queuedCount` and a `next` hint. If cancellation is still underway,
  `stopPending` is true and `stopped` is false. Wait for the outcome before
  sending another task. An idle thread is left alone (`stopped: false`).
- `thread queue ID` lists the waiting messages, oldest first: `messageId`, `state`
  (`queued`, `paused`, `held`, `steered` or `resume`; `paused` is a person's message
  behind a task that was stopped or failed, and waits for them), `fromThreadId`, `mine`, `createdAt`
  and a 240-character `preview`. A held message whose delivery the harness never
  confirmed also has `deliveryUnknown`, the reason.
- `thread unqueue ID MESSAGE_ID...` or `--all` withdraws waiting messages.

Who may do what:

- A thread credential acts only on threads under it in the lineage (any depth), never
  on itself, an ancestor, a sibling or another root, and must give `--reason` to
  stop. `--from` cannot name another caller.
- A thread withdraws only messages it sent. The sender is recorded when a local
  thread's message is queued (`cli:prompt-from:<id>`); for messages queued by an
  older Supervisor it is read from the header the receiver sees. The owner's prompts
  and other senders' messages stay in the queue.
- The machine's own credential acts for the owner: any thread, any waiting message.
- A request from another device is accepted only from a thread the delegate's lineage records as its ancestor ([Other devices](#other-devices)).
- A message already steered into the running turn cannot be withdrawn.

After a stop the delegate runs what still waits in its queue. A stop does not close
or delete the delegate (operations `stop`, `queueList`, `queueRemove` in
`crates/supervisor/src/interaction.rs`; `crates/runtime/src/interaction/control.rs`).

## Progressive reads

The default is the **latest 3 turns**, oldest first within the page, containing user input and **all** stored agent-facing text, including progress and final replies. This shares the Web's conversation query and storage, but does not apply the Web summary's final-reply-only folding. Status queries contain no conversation history.

`--turn` expands a paged item directory; `--item` reads its text/detail; `--raw` reads chunks of the exact stored JSON, including provider extensions. References lead to the existing attachment interfaces. Unknown or missing timestamps remain null. No unstored provider logs are synthesized.

`--view summary` is the compact first read of a whole conversation. It uses the
[Text Context](thread-summary.md) extraction of public prose, keeping each user
message (initial question or steer) and the assistant's last message before the
next one, its reply; progress commentary, tools and reasoning are left to the turn
reads. Messages are grouped by turn, oldest first, and each turn has its `id`,
`ordinal`, `status` and an `overview` command (`pockymoe transcript ID --turn
TURN_ID --view overview`). A page holds the newest 10 turns (`--limit`, at most
50), each message capped at 1,500 Unicode characters keeping its beginning, and
16,000 characters in all. `truncated: true` marks a cut message. When the page's
budget runs out, it starts at the oldest turn it could show, which can lack its
earlier messages; read that turn with its `overview` command. `next` pages older
turns with `--before-turn`. Turns with no public text (tools only, or control
prompts) are listed with no messages. `--turn`, `--item`, `--raw` and offsets do
not apply to this view.

```json
{
  "threadId": "THREAD_ID", "view": "summary", "truncated": false,
  "turns": [{
    "id": "TURN_ID", "ordinal": 7, "status": "completed",
    "messages": [
      {"role": "user", "time": "2026-10-23T08:00:00Z", "text": "Why does the build fail?"},
      {"role": "assistant", "time": "2026-10-23T08:03:10Z", "text": "The lockfile pins an old version; I updated it and the build passes."}
    ],
    "overview": "pockymoe transcript THREAD_ID --turn TURN_ID --view overview"
  }],
  "nextBeforeTurnId": "TURN_ID",
  "next": "pockymoe transcript THREAD_ID --view summary --before-turn TURN_ID --limit 10"
}
```

A line `pockymoe_session_id: THREAD_ID` or `pockymoe_session_id: DEVICE/THREAD_ID`
in a prompt names a Pockymoe thread whose history the user wants the agent to
consult. The bundled skill tells agents to read it with the summary view first,
then only the turns that matter with `--turn TURN_ID --view overview`, expanding
items only when needed. `DEVICE/THREAD_ID` naming the agent's own Supervisor reads
locally (see below).

Every response includes discovery/continuation commands when more content exists. The overview bounds turn count, item count and text preview size, with roughly 16,000 preview characters across a page; individual detailed reads return up to 8,192 Unicode characters. `truncated` is explicit. Follow `next`, `detail`, `expand`, `nextOffset` or `nextTextOffset` to continue. Text offsets count Unicode characters, not bytes. Active records are mutable; `observedAt`, `updatedAt` and turn status distinguish live reads from completed history. Re-read a growing item to fetch its latest tail.

## Local connection and identity

A serving Supervisor creates a private connection file next to its SQLite database, replacing the `.sqlite` suffix with `.cli.json`. Unix creation permissions are `0600`. A local shell can use:

```sh
pockymoe --cli-config /path/to/supervisor.cli.json thread list
pockymoe --cli-config /path/to/supervisor.cli.json --from THREAD_ID thread send OTHER_ID hello
```

Managed ACP processes receive `POCKYMOE_URL`, `POCKYMOE_TOKEN` and `POCKYMOE_THREAD_ID`, plus a PATH whose first entry provides `pockymoe` for the running binary. Release binaries carry a platform suffix, so the Supervisor links `pockymoe` in `<database>.cli-bin/`; otherwise an older global install could shadow newer commands. The same context reaches client-owned ACP terminal commands. Creation and session loading bind identity to the Pockymoe thread. A fork that shares a parent process is loaded independently when it needs a different CLI identity. The first normal prompt in a managed session carries the introduction from `pockymoe skill`. The service records the thread, provider session and skill revision. Reconnecting to a known session reuses the record. Switching sessions, changing the instructions or observing context compaction rearms delivery. Hidden control prompts omit it. Harnesses that do not signal automatic compaction may require an explicit `pockymoe skill` read.

CLI connections use a loopback HTTP URL and bypass system proxies. Managed processes receive an opaque thread-bound bearer credential; the local connection file holds a machine credential for discovery and messaging. `POST /api/cli` rejects missing/invalid credentials even in local mode and rejects trusted Relay-forwarded requests. Child deletion verifies the authenticated parent. Creation binds the parent to the credential's thread (see above). Managed peer sends bind attribution to the credential: omitting `fromThreadId` cannot bypass delivery checks and a conflicting `--from` is rejected. Machine credentials still support explicit attribution. Shared filesystem access is not a per-agent isolation boundary. The owner can still close a device or workspace to agents outside it ([agent isolation](agent-isolation.md)). Do not publish or print the connection file/token. Full thread URLs use `info.relayDeviceId` (with legacy `deviceId` compatibility) to select local handling or another device.

## Other devices

Cross-device operations stay on the local CLI connection and use end-to-end encrypted
relay requests between devices of the same owner. Access defaults to off on each
device and only governs requests into it: a device with access off still reaches
others, and still takes inbox replies and completion notifications for its own
threads from the devices they sent to. `device list` works before opting in and reports this device's `peerAccess`.
`device access` views it; `device access on|off` and `device trust DEVICE
--reset` require a local machine credential. Trust reset follows independent
verification of the peer's `relay-fingerprint`. A device shared with other
people who can control its agents cannot reach your other devices: its requests
fail with `peer_source_shared`, whose message lists the shares that cause it,
and `device list` marks it `sharedControl: true`
([agent isolation](agent-isolation.md#devices-shared-with-other-people)).

```sh
pockymoe device list
pockymoe device workspaces DEVICE
pockymoe thread list --device DEVICE
pockymoe thread capabilities --view agents --device DEVICE
pockymoe thread capabilities --view models --device DEVICE --workspace WORKSPACE_ID
pockymoe thread create --device DEVICE --workspace WORKSPACE_ID --name helper "Build it"
pockymoe thread create --device DEVICE --workspace WORKSPACE_ID --tasks-file tasks.json
pockymoe thread wait helper
pockymoe thread stop helper --reason 'wrong branch'
pockymoe thread close helper
pockymoe thread status DEVICE/THREAD_UUID
pockymoe transcript DEVICE/THREAD_UUID --limit 1
pockymoe transcript DEVICE/THREAD_UUID --view summary
pockymoe thread send DEVICE/THREAD_UUID 'Review this' --attach ./file
pockymoe outbox
```

`DEVICE` is a relay ID or unique case-insensitive name. Qualified targets and Web
URLs require a thread UUID. Lineage names, `parent` and `root` need no device: they
resolve in the whole lineage, wherever the thread runs.
A `DEVICE/THREAD_UUID` or Web URL whose device ID is this Supervisor's
`relayDeviceId` (or legacy `deviceId`) is treated as a local thread, so every local
command accepts it. For a thread on another device, the
CLI rewrites the transcript's continuation commands (`next`, `overview`,
`detail`, `expand`) to `DEVICE/THREAD_UUID`, so they can be run as printed.
Remote send supports all four delivery modes; completion results return to the
sender's local passive inbox, and cross-device mail includes `replyTo` for replies.
Task boards and inboxes remain local to their device.

A thread created by another thread with `--device` and a target workspace is a delegate by default.
It has a name and `parent`, counts toward the same depth and 20-thread limits, appears
in `thread tree`, and the same commands (`status`, `send`, `ask`, `wait`, `wait --wake`,
`stop`, `queue`, `unqueue`, `close`, `delete`) control it under the same rules. What
differs:

- The target device and workspace are chosen explicitly, and the approval mode is not
  inherited. The target keeps its own checks: peer access, isolation, worktree and
  preview protection.
- Authority comes from the lineage both devices recorded at creation and the device
  identity the transport proved. Knowing an ID, naming another `--from` or having the
  same name gives none. Without a delegating thread (the owner's own create), or with
  `--detach`, the new thread has no parent.
- A device that does not answer makes its delegates `unverified`, with
  `lastConfirmedAt` and `lastConfirmedState`; that is never settled or done. A wait
  returns after 30 seconds of silence, a wake stays registered and fires on the real
  state after recovery. One that refuses (access withdrawn, isolated, shared) reports
  `refused`.
- Creations, stops, closes and deletions are never saved for later or repeated. When a
  reply is lost the command says the outcome is unknown; a creation keeps its slot
  (`creating` in the tree) until the device answers, and the parent is then told.
- A device running an older version refuses such a creation with a request to update
  it, and creates nothing.

A question with `thread ask` keeps its deadline on the asking device and ends as
`answered`, `timedOut`, `refused`, or `timedOut` with `deliveryUnconfirmed` when it is
not known whether the other device got it. A parent on another device is prompted
promptly, as a local one is, but not for a question whose deadline passed while it was
offline; a later answer is marked `lateReply`. For threads that are not your delegates,
`inbox wait --from-thread DEVICE/THREAD_UUID --kind result --kind question --wake`
(a mail wake, below) avoids polling. Records, operations and limits:
[the cross-device contract, §18](cross-device-peer.zh.md#18-跨-device-委派).

Up to 20 attachments are staged locally, uploaded to the target thread's incoming
directory, and listed in both the message and the receipt's `attachments`
(directories become zip files).

Only inbox/queue sends with retryable relay/offline/timeout failures enter the local
durable outbox. Its worker scans every five seconds, retries after 5 s, 15 s, 60 s,
5 min, then every 15 min, and expires records after seven days. Success removes the
record and staged files; expiry or a permanent error mails a passive status failure
to the local sender. A `--now` correction is never kept for later: its error says
that nothing was sent, or, after a timeout, that it may have arrived and which
`--request-id` repeats it safely. See [the cross-device contract](cross-device-peer.zh.md).

The JSON facade has `operation` values `info`, `skill`, `list`, `show`, `status`, `backends`, `models`, `create`, `createConfigured`, `createBatch`, `send`, `transcript`, the inbox operations, and the coordination operations described below (`resolve`, `tree`, `wait`, `wake`, `close`, `roles`, `inboxWait`, `inboxWake`, `ask`, `task*`). It delegates to the existing runtime service; it does not connect directly to a provider app-server. Request DTOs use camelCase in `crates/protocol/src/interaction.rs`.

Optional notification subscriptions and explicit retry receipts use the existing KV table. Retry records store a content hash rather than duplicate prompt text. Subscriptions bind to the consumed turn in the queue-consumption transaction; turn completion and notification enqueue commit together. A lightweight worker resumes pending continuations and checks terminal subscriptions. Harness setup failures leave the accepted prompt queued, expose `lastError` and back off before retrying. An in-progress external operation interrupted by a process crash is not automatically re-executed by this feature.

Threads on **other people's** devices in the same project (or a project an
admin opened a channel to) take passive inbox mail only, through
`pockymoe project threads` and `pockymoe thread send project:DEVICE/THREAD`; the
rules are in [orgs and projects](orgs-and-projects.md#project-messaging).

## Validation

A Docker end-to-end check lives in [e2e/thread-interaction](../e2e/thread-interaction/README.md). The [skill](../skills/thread-interaction/SKILL.md) teaches discovery, handoff, waiting, creation and progressive reads. `pockymoe skill` fetches the running Supervisor's embedded guide, falling back to the CLI's copy if offline or talking to an older Supervisor.

## Sending and asking

A caller states one intent; `crates/cli/src/send.rs` maps it to the request.

| Command | Request | Receiver idle | Receiver running |
| --- | --- | --- | --- |
| `thread send ID TEXT` | `inbox`, kind `status` (or `--kind result\|question`) | stays in its inbox | stays in its inbox |
| `thread send ID --in-reply-to MESSAGE_ID TEXT` | the same, with `inReplyTo` and `replyToSender` | the same; a waiting `thread ask` returns it | the same |
| `thread send ID --task TEXT` | `queue`, kind `task` | starts as its next turn | starts after the whole turn and earlier work |
| `thread send ID --now TEXT` | `direct`, kind `task` | queued as its next turn; the receipt says there was nothing to correct | put into the turn running at acceptance, or refused |
| `thread ask ID QUESTION` | `ask` | see [Ask](#delegate-outcomes-asks-and-mail-wakes) | see there |

- `TEXT` and `QUESTION` are one argument. `-` reads stdin (UTF-8, at most 256 KiB),
  and `--` comes before text that starts with a dash. Blank text is refused.
- `--task`, `--now` and `--in-reply-to` exclude each other. `--reason` belongs to
  `--now` and is required unless the receiver is the caller's own delegate.
  `--notify-on-complete` and `--retry-failed` need `--task` or `--now`.
- A reply goes back to the sender. `MESSAGE_ID` must be in the caller's inbox and
  come from `ID`, including its device or project; otherwise the send is refused
  and names the right recipient. This device checks it before the message leaves.
- The subject defaults to the first nonempty line, up to 72 characters.
- `--task` and `--now` always carry a request ID. If the Supervisor's answer is lost,
  the error gives the `--request-id` that returns the receipt without a second send.

**Older syntax.** `--text`, `--text-file`, `--after-turn`, `--delivery`,
`--notify-delivery` and `--interrupt-reason` (and `--subject`, `--text`,
`--text-file` of `ask`) still work with their original rules, but help no longer
lists them. `--kind task` without a timing is refused by a running receiver
(`timingUnspecified`), `--delivery steer` needs a running one, and `--in-reply-to`
accepts any recipient. Combining them with a `TEXT` argument, `--task` or `--reason`
is an error, never a guess. `thread create` sends its initial prompt with `queue`.

`inbox` / `inbox list` returns bounded previews of unacknowledged messages; `inbox read ID` expands one message; `inbox ack ID...` marks handled messages while retaining history for 30 days after acknowledgement. `--thread ID` selects a mailbox. Listing and reading never trigger turns or mark messages processed. `thread status` reports `unreadMessageCount` and `unacknowledgedMessageCount`. Reading a message removes it from the first count. It remains in the second until acknowledged or superseded. Mail uses namespaced records in the existing KV store, with partial indexes for unacknowledged mail and indexed reply lookups.

Since 0.12.48, completion subscriptions on executable messages always deliver to the passive inbox; `--notify-delivery queue` is rejected before acceptance. Still-pending legacy subscriptions also deliver to inbox, never waking or queuing the caller. Already-enqueued input is preserved. Parents actively inspect inbox/status/transcript at checkpoints. Passive mail rejects completion subscriptions because there is no corresponding receiving turn.

## Correcting a running turn

`thread send ID --now TEXT` (`delivery: "direct"`) requests immediate handling. The server resolves idle to a durable continuation and running to steering within the acceptance transaction, after request-ID deduplication. Other states are rejected. An idle-route continuation keeps its original route if other work starts first.

A session that cannot take input during a turn is refused before acceptance, and nothing is stored. Accepted steering targets that specific turn; failures or a replaced/finished turn remain held, never silently becoming a continuation or steering a replacement turn. Retries reuse the original route. Held input is excluded from background draining.

### What a correction's receipt says

`delivery` is where the message is, and `requestedDelivery` what was asked for. Each
adapter's `send_input` reports how its harness took the message (`SteerOutcome` in
`crates/runtime/src/actor.rs`), and `Supervisor::settle_steer`
(`crates/runtime/src/service/steer.rs`) writes that to the receipt's `steering`.

| `delivery` | `steering.outcome` | Meaning |
| --- | --- | --- |
| `queued` | none | Accepted as later work, not started. `waitsForTurn` names the running turn and `queuedAhead` counts the work accepted before it |
| `steered` | `injected` | Added to the running turn's input |
| `steered` | `deferred` | The harness holds it until an open approval or question is answered, then reads it in the same turn (native Claude) |
| `steered` | `awakened` | It woke the main agent, idle while its subagents worked (DSH) |
| `steered` | `concurrentPrompt` | A second prompt in the same turn; the step in progress may end early (Antigravity) |
| `steered` | `continued` | A prompt for the same turn, whose foreground was idle while background tasks ran (Claude over ACP) |
| `held` | `notDelivered` | The harness refused it, or the turn ended first |
| `held` | `unknown` | The harness may have received it: no answer, a lost connection, or an answer that says neither |
| `withdrawn` | none | A repeated request whose message was withdrawn with `thread unqueue` |
| `outboxed` | none | Stored on the sending device only; the other device has not received it |

- `steering.acknowledged` is true when the harness answered that it took the message
  (Codex `turn/steer`, DSH, `_session/steering`). False means that it was written and
  the protocol has no answer (native Claude's stream, concurrent and continued prompts).
- `steering.turnId` is the turn that took it and `harnessTurnId` the harness's own ID.
  `steering.awaitingAnswer` marks an approval or question that was open at that moment,
  in any harness. `note` says the same in words.
- No receipt proves that the model read or followed the message.
- A repeated request ID returns the first outcome. A delivered message and one with an
  `unknown` outcome are never sent again; the latter is kept as
  `cli:steer-unconfirmed:<id>` until it is withdrawn.

### Mid-turn steering across harnesses

A harness advertises mid-turn steering through `capabilities.turns.steer`. Native Codex sends `turn/steer` with the native turn ID, after checking that the session still runs the targeted Supervisor turn. Native Claude writes a user message, with priority `later` while a card is open. Both use their direct protocols, and ACP harnesses that declare `_meta.steering.supported` receive `_session/steering` (with Claude's `promptRequired` follow-up when foreground work is waiting on a background task).

Google Antigravity (`agy acp`) does not advertise `_meta.steering.supported`, so its adapter (`AntigravityAdapter`) enables `turns.steer` with concurrent-prompt steering: `send_input` writes a second `session/prompt` to the active ACP session, which causes `agy` to settle the previous prompt with `end_turn` immediately and continue the running turn under the steered request. Pockymoe tracks pending prompts inside the active turn loop so the turn finishes only when the last pending prompt responds (using its stop reason), rejects late steers once the last prompt has already settled (`conflict:`), cancels all in-flight prompts on `session/cancel`, and relies on the Supervisor's recorded steer item because `agy` emits no `user_message_chunk` echo. Unverified ACP harnesses do not enable concurrent-prompt steering.

A thread may send direct/steer to its own delegates without a reason; to any other thread it needs kind `task` or `question` and an `interruptReason` (`--reason`). Completion notification delivery is always inbox. Claude `CronCreate` / `/loop` can independently wake its native session while the harness process remains alive; that is not an automatic completion callback. See [scheduled history recovery](claude-scheduled-history.md) for visibility and persistence limits.

## Delayed unread inbox reminders

New inbox messages carry `readAt`, `remindAfter` (creation + 10 minutes) and
`remindedAt`. Every 30 seconds, the interaction worker checks for overdue,
unread, unacknowledged, non-superseded mail. If the recipient is open, has no
active/recovering turn and no queued or held input, it queues one normal durable
continuation summarizing the waiting subjects. The reminder and subsequent work
use the existing turn/history recording path.

A batch includes all currently unread, unreminded messages in that mailbox.
Marking the batch reminded and enqueueing the continuation are one transaction;
restarts cannot duplicate it. Further batches are spaced at least 10 minutes
apart. The reminder never acknowledges mail or reopens a closed thread.
Historical messages without `remindAfter` are not enrolled retroactively.

Hourly maintenance removes mail acknowledged more than 30 days ago, keeping
recent handled mail available to `inbox read` and `inbox list --all` for review.
Unacknowledged mail is never expired. Older acknowledged replies are also kept
while they resolve an unacknowledged question, so cleanup cannot turn an answered
question back into a blocker. Once that question is acknowledged or deleted,
its expired replies become eligible at the next cleanup. Reminder and wake scans
use indexes to avoid reading and parsing acknowledged history; replies are exact
indexed lookups, including replies already acknowledged.

`inbox read` and inline messages returned by `inbox wait` or `thread wait` record
`readAt` and cancel their reminder eligibility, as does being listed at the start
of a turn. A question to its asker's parent that was answered or expired is not
reminded of. Listing bounded previews does not. Reading
still does not acknowledge or remove messages: counts and the default list retain
unhandled messages until explicit `ack`. Use blocking wait or an explicit delegate
wake for required handoffs; the delayed reminder is a fallback, not a replacement.

## The interaction worker

One background worker per Supervisor (`crates/runtime/src/interaction/worker.rs`)
starts queued continuations, fires wakes, delivers `thread ask` questions, runs
due automations and plugin schedules, and does the periodic upkeep above.

- **When it runs.** A pass runs as soon as something announces work: every site
  that queues a continuation (sends, wakes, asks, reminders, automations, Treer
  and host mail, Web prompts), registers or cancels a wake, stores mail, changes
  an automation, records a command's end or resumes a paused integration thread
  calls `Supervisor::notify_interaction`, and thread events that can make
  something ready (`thread.updated`, a turn completed or failed, a request on a
  watched thread) wake it too. Otherwise it sleeps until the earliest known
  deadline (a time rule's `nextRunAt`, a mail wake's `expiresAt`, a failing
  queue's backoff, a member about to count as stalled) and at most 500 ms. A
  burst of events is one pass. So a queued message starts at once; the 500 ms
  bound only matters for state changed without an event.
- **What a pass reads.** It begins with one combined read (a single statement):
  whether automations have work, the earliest time rule, whether wakes and asks
  exist, the earliest mail-wake expiry, and the threads whose continuations can
  start. An idle device's pass is that one read. Automations run only when they
  have work (or the availability sweep is due); queues are read only for the
  threads the read named; a queue whose failure record said "not yet" is not
  read again before its backoff ends or new work is announced.
- **Wakes and asks** are read only after something that can make one ready:
  an announcement, an event on a thread a pending wake or ask involves (its
  caller, members, mail senders, asker or recipient), any turn's end (it can
  leave mail), an expiry or stall deadline, and every 30 seconds as recovery.
  Each member's state is read in one read transaction. A question for a busy parent
  also sets the time of its next look (gathering, spacing, or 15 s).
- **Every 30 seconds** (and at start): completion notifications left by a crash
  between a turn's end and their delivery, the Plane plugin's background task
  (turning a plugin on or off starts or stops it directly), the unread-mail
  reminder and held command cleanup. Every 10 minutes: Host guardian receipts.
- **Plugin schedules** keep each installed plugin's manifest until its file
  changes and each schedule's next due time in memory, so the per-second check
  reads neither disk nor database until a schedule is due.

## Peer communication policy and inbox snapshots

The runtime enforces peer delivery rules at acceptance, including calls from older
CLIs: queue requires `kind=task`; direct/steer requires `kind=task|question` and a
nonempty `interruptReason` (CLI `--reason`, up to 500 characters) unless the receiver is the sender's own delegate. Rejected
messages are not stored or dispatched, and the error names the required delivery.
There is no silent downgrade. Human Web prompts and unattributed machine sends retain
their execution routes. Accepted legacy request-ID retries return their saved receipt;
omitted new fields preserve the pre-policy fingerprint.

`topicKey` (CLI `--topic-key`, up to 120 characters) opts a **full inbox status
snapshot** into replacing older active status from the same sender to the same
recipient on that topic. Results, questions, tasks and correlated replies cannot
coalesce. Replaced records retain their text/ack state and identify `supersededBy`;
read/list --all exposes them, while unread counts, notices, list and wait omit them.
The receipt reports `supersededMessageCount`. Publish snapshots in order, using stable
request IDs for retries; do not use this for patches or safety corrections.

Inbox list/wait accepts `fromThreadIds` and `kinds` (repeatable `--from-thread` and
`--kind` on the CLI). Filtering and `--new` exclusions happen before pagination/limits,
so a backlog cannot hide a matching result. Nobody has to poll: new mail is part of
the next turn's start (below). When blocked on results, include questions in the
wait.

## What a turn starts with

`interaction/digest.rs` puts a `[remoteCodex: N unread peer messages. …]` block
before a turn's prompt, for the harness only (it is never stored as the prompt).

- **New mail, once.** It lists mail that is unacknowledged, not superseded, and was
  neither read nor carried by a Supervisor prompt before: kind, subject, sender
  (name and ID), message ID, the message it answers, and its text on one line. At
  most 5 messages and 240 characters of each text, so 1,200 in all; a shortened one
  names its `inbox read` command and the rest are counted. Order: `thread ask`
  questions, other questions (oldest first), replies, tasks, results, status; then
  plugin and project mail, and last questions whose asker went on.
- **Prompted is not read.** In the transaction that lists them the messages get
  `promptedAt`, nothing else: they stay unread and unacknowledged. If the turn
  fails, they are given back and the next turn lists them again.
- **What still waits.** Questions shown earlier and not yet answered or acknowledged
  are counted in one line with up to 3 IDs.
- **Left out.** Mail the prompt itself carries, mail a pending wake of the thread is
  about to deliver, and questions the thread has answered. A prompt that is a
  harness command (`/compact`) or sets a goal gets no block; the next turn has it.
- **Other people's text.** Control and text-direction characters are removed. Of
  project mail and plugin mail only what it is and its ID are named.

## Coordination (0.12.53)

Runtime migration 10 (`agent_coordination`) adds `agent_name`, `agent_role`, `worktree_path` and `closed_at` to `threads`, plus the `agent_tasks` / `agent_task_deps` tables. Code: `crates/runtime/src/interaction/{agents,tasks}.rs`.

- **Names.** `thread create --name N` stores an address unique among the open threads of one lineage (partial unique index on `root_thread_id, agent_name` where not closed). The CLI resolves a non-UUID target, and `self`/`parent`/`root`, through the `resolve` operation from the caller's lineage.
- **Close.** `thread close` sets `closed_at`. The open-thread cap now counts `closed_at IS NULL` threads that are not failed or interrupted: a delegate whose turn finished is `idle` and keeps its slot until closed (previously nothing ever set a thread `completed`, so finished delegates held slots forever). Starting a turn clears `closed_at`; sending execution to a closed delegate checks the cap first. `--remove-worktree` runs `git worktree remove`, which refuses dirty checkouts. Closing also ends the delegate's harness process ([harness lifecycle](harness-lifecycle.md)) and with it every process the delegate started. When one of them listens on a port with an enabled web preview, `close` and `delete` are refused (409) with the port and process named, so a preview link is never left pointing at a service that was just ended; `--stop-preview-servers` (`stopPreviewServers`) proceeds, and the receipt lists them in `stoppedPreviewServers` ([port previews](port-previews.md#the-service-behind-a-mapping)). The CLI closes several targets per call and exits nonzero if any fails.
- **Wait.** `thread wait` (`wait`) blocks server-side until the listed threads settle (no in-progress turn and no queued continuation), any one blocks - a pending approval, or a `question` it mailed that has neither an `--in-reply-to` reply in its inbox nor an acknowledgement - or stalls (below), or the timeout (default 300 s, max 1800 s) passes. It returns each thread's state, `outcome`, `consecutiveFailures` and last turn's closing message. A caller with an identity also gets its mail from them, so it need not open its inbox: `questions` (ID, asking thread, subject, text up to 4,000 characters, `expiresAt`, `answerCommand`; one it was shown before has `shownBefore` and `readCommand` instead of the text) and, of settled members, unread `results` (`sameAsClosingMessage` instead of a text that repeats the closing message). `thread ask` questions of its other direct children are added with `notWaitedFor`, without ending the wait for them. What it returns is marked read and prompted in one transaction. `inboxWait` also takes `inReplyTo` (CLI `--in-reply-to`): only replies to that message. `inbox wait` (`inboxWait`) blocks until matching unacknowledged mail exists and returns it inline; `--new` excludes, by id, mail that was already waiting. Both wake on bus `thread.updated` events with a 1 s fallback tick; the CLI extends its HTTP timeout by the wait.
- **Wake.** `thread wait --wake` stores a one-shot `cli:wake:CALLER:ID` KV record (members must be the caller's descendants; at most 3 pending per caller, mail wakes included). Registering a wake on exactly the delegates of one already pending returns that wake (`alreadyRegistered: true`, now nested under the current task) instead of a second one that would report the same settle twice. The interaction worker fires it when every member settles or one blocks or stalls; the header line says which (`have settled`, `is blocked` or `is stalled`), followed by a line saying the report adds information to the delegated task rather than giving a new instruction, then each member's state, outcome and closing message. If the caller is running a turn and its harness takes steers (Claude also while it waits on a native subagent), the report is steered into that turn; if steering fails, or the caller is idle or its harness cannot steer, it is queued as a single continuation. Its prompt origin is `system`, so it is not counted as the user's speech. Until it fires, the caller's thread detail lists it in `pendingWakes` (members with name and thread status), shown above the composer's corner as a small bell counting the agent threads (a tap lists them with their state and says when the wake comes); a queued wake report names its source in the queue instead of its header. This is an immediate, receiver-requested continuation, not an automation; the delayed inbox reminder below is a separate fallback.
- **Task board.** Tasks are numbered per lineage root. `task claim` is a single transaction guarded on `status='pending'`; dependencies (`--after`) must be completed before a claim. A null claim reports `finished` (nothing pending, or nothing in progress that could unblock what is pending) and task counts; `task claim --wait` blocks while pending work is only blocked on in-progress tasks. `task done` mails the creator the result and mails assignees of newly unblocked tasks; `--assign` mails the assignee. All mail is passive.
- **Efforts.** `thread create --reasoning-effort E` (and a role's `effort`) must be one the model lists in discovery when it lists any. Discovery learns a model's efforts from sessions on that model, so a model can list none for a while; then the effort is accepted as given, the receipt carries `reasoningEffortUnconfirmed: true`, and the harness applies or refuses it when the session starts (a refusal fails that turn visibly). Efforts are short tokens (letters, digits, `-`, `_`). A harness model list that omits a model's efforts is filled with the efforts learned from a session on it.
- **Roles.** `--role R` reads `.pockymoe/agents/R.md` from the workspace, then `~/.pockymoe/agents/`; the pre-rename `.remote-codex/agents/` directories are still read after each. Front matter (`model`, `effort`, `agent`, `description`) supplies defaults the caller can override; the body is staged in KV and prefixed to the thread's first turn only.
- **Worktrees.** `--worktree [--worktree-branch B]` creates `../REPO.worktrees/SLUG` on branch `agent/SLUG` (or `agent/SLUG-N` when that branch already exists; an explicit branch is checked out as is) from committed HEAD before the harness session starts (and removes it if the session fails to start). Session start, resume, goal and capability calls use the worktree as cwd. For an existing thread, `pockymoe worktree` creates and registers working copies, inspects actual cwd, and selects an idle thread's default checkout; see [worktree management](worktrees.md).
- **Tree.** `thread tree` lists the lineage depth-first with each thread's state, unread count, current task, role and worktree, plus task counts.

## Delegate outcomes, asks and mail wakes

Code: `crates/runtime/src/interaction/{coordination,ask,wakes}.rs`. Everything is
stored in the KV table; there is no migration.

- **Stalled.** When the worker cannot start a thread's queued continuation (the
  harness or provider is missing, a session cannot load; not `conflict:` errors,
  which only mean "not now"), it stores `lastError` as before and records the
  failure in `cli:stall:THREAD` (`since`, `lastAt`, `failures`, `error`). Failed
  starts back off: 5 s after the first, doubling up to 15 min. After 12 failures
  in one period (about 1.5 h) the queue is parked: the worker no longer starts it
  on its own, even after a restart, because a missing session or harness would
  otherwise start a harness every few seconds indefinitely. Work queued after the
  last failure is tried at once (and the whole queue with it), so sending again
  retries. A failure that does not follow the previous one directly (within that
  failure's backoff pause plus 5 s) starts a new period, and a record whose last failure is older than the
  oldest queued continuation is ignored, so failures of withdrawn work cannot make
  a fresh queue look stalled. A thread whose state would be `queued` is `stalled` once the period has
  at least 3 failures and is at least 30 s old; a started turn deletes the record.
  `stalled` is unsettled but needs attention like `blocked`: `thread wait` returns
  at once with `stalled: true` and a `next` hint (fix the harness, `thread stop
  --clear-queue`/`thread unqueue --all`, or close and recreate it). A delegate wake
  fires as `is stalled` with the error; the record then lists the caller in
  `reported`, so a wake that caller registers again for the same stall waits for a
  change (a started turn, settling) instead of firing again. In fake-runtime labs,
  a thread created with `--provider acp --agent e2e-missing-harness` has a session
  that can never load, which stalls its queue.
- **Outcome.** Member state (`thread wait`, wake lines, `thread tree`) and `thread
  status` carry `outcome` and `consecutiveFailures`; `lastTurn` carries the last
  turn's own `outcome`. `outcome.kind` is `stalled` (`error`, `failures`, `since`)
  or `blocked` (`waitingOn`) while that holds, otherwise how the last finished turn
  ended: `completed`, `failed` (`error`, at most 600 characters) or `interrupted`
  with `by`: `owner` (the Web or machine-credential Stop), `thread` (a caller's
  `thread stop`, with `byThreadId` and its `reason`), `restart` (an update restart,
  or the lost connection that startup reconciliation records) or `unknown`. The
  stopper is recorded in `cli:interrupted-by:TURN`; the first record wins, so a
  `thread stop` is not overwritten by the Stop it performs. A running thread has no
  outcome yet. `thread status` also has `state`, which adds `queued`, `blocked` and
  `stalled` to `status`. Wake lines keep `- NAME (ID): STATE` first and add `N
  failed turns in a row` and an `outcome:` line before the closing message.
- **Failure breaker.** `consecutiveFailures` counts trailing failed turns, skipping
  one in progress; an interrupted or completed turn ends the run. A send made with
  a thread credential of an executable task (`queue`, `direct`, `steer` with kind
  `task`) to one of its descendants with 3 or more is refused, naming the count and
  the last error, pointing at `thread status` and `transcript`, and offering
  `--retry-failed` (`retryFailed`) for an intended retry. The check runs after
  request-id deduplication, so an accepted send keeps its receipt, and
  `retryFailed` is not part of the request fingerprint. The owner (machine
  credential, Web) is never refused; mail and questions are never refused.
- **Delegate contract.** The first executable task a thread receives from one of
  its ancestors stages `cli:contract:THREAD`; the next turn start prefixes it to
  the harness prompt only (after the role, like it) and records
  `cli:contract-sent:THREAD`, so it is sent once per delegate. It names who the
  delegate works for, says its final message is reported automatically, asks for
  evidence in that message (files, commit, exact test command and result), tells it
  to use `thread ask parent` when blocked, and not to create delegates unless the
  task asks. It is under 600 characters and holds no credentials. Like the
  `[remoteCodex: ...]` discovery notice it is never stored as the turn's prompt, so
  the transcript, queue listings, sender parsing (`control.rs`) and summaries see
  only the sender's message.
- **Ask.** `thread ask TARGET QUESTION` (`ask`) stores a passive
  `question` from the caller (marked `ask: true`) and blocks until a reply to it
  arrives in the caller's inbox (default 600 s, max 1800 s). It returns the reply
  inline (`answered: true`, `reply`) and marks it read, not acknowledged.
  `--request-id` makes a rerun the same question: the saved receipt is returned and
  the wait resumes. While the asker is blocked, its own state is `blocked` on that
  question. How the question ends depends on who is asked (next two sections).
  Prompt delivery: an ask to an **ancestor** is recorded in `cli:ask:RECIPIENT:ID`
  (`promptDelivery: "prompt"`). The interaction worker, serialized with turn
  admission, queues it as one continuation as soon as the recipient is idle (open,
  no turn in progress, nothing queued): the usual peer header `[Pockymoe question
  from thread ID | subject]`, an `Immediate handling needed:` line saying the sender
  is blocked and how to reply, then the question, with prompt origin `peer`. The
  question is then marked read. A busy recipient gets it at its next idle moment, or,
  when it is the asker's own parent, in its running turn (below). A recipient with a
  pending delegate wake covering the asker hears the question only there
  (`promptDelivery: "wake"`): the blocked report quotes each open question to the
  caller (up to 1,500 characters) with the command that answers it, firing it drops
  any prompt record for those questions and marks them read, and the question never
  costs two turns. If that wake is cancelled, a question to the parent is delivered
  the ordinary way. The record is also dropped without a turn when the question is
  read, answered, acknowledged or expired first, or when the recipient is closed.
  Limits: one open prompt-delivered question per asker and recipient, and 3 waiting
  per asker; past them, and for recipients that are not ancestors or are on another
  device, the question is ordinary passive mail (`promptDelivery: "passive"` with a
  `promptDeliveryNote`).
- **Asking the parent ends by itself.** For a question to the asker's direct parent
  on this device, `cli:asking:ASKER:QUESTION` records `to`, `expiresAt` (acceptance
  plus the timeout), and once it is over `endedAt`, `outcome` and `replyId`. The
  mail repeats `askExpiresAt`, `askEndedAt` and `askOutcome`. Records go 30 days
  after their deadline.
  - *Answered* only by mail with `inReplyTo` from the thread that was asked, or from
    the owner. Another thread's reply is stored and its receipt says that it does not
    answer. Nor does a reply sent into the asker's turn or queue, which it cannot read
    while blocked (`askNote` in the receipt). Acknowledging does not answer either: `inbox ack` returns the question in
    `stillAwaitingAnswer` and the asker stays blocked.
  - *Expired* at `expiresAt`: the command returns `answered: false`, `timedOut: true`,
    `questionId`, `questionShown` (whether a prompt or a read showed it to the
    parent) and a `message` telling the asker to decide from what it knows and is
    authorized to do and to continue; what needs approval still waits for approval.
    Undelivered prompts, notices and reminders for it are dropped, and the asker no
    longer counts as blocked. The stored deadline decides, also for a rerun.
  - *Late*: the deadline is compared with the moment a reply is accepted, in that
    transaction, so a reply and an expiry never both win. A reply after it is mail
    with `lateReply: true` and no reminder, and its receipt says the same.
  A question to anyone else has no such record. When its wait times out it stays open
  until it is answered or acknowledged, and the command says how to wait again.
- **No mutual waiting.** Asks that are blocked now are known in memory
  (`interaction/waits.rs`). An ask whose target waits, directly or through others,
  for the asker's own answer does not block: it returns `waitCycle`, the questions
  from the target to the asker, the last with its text and `answerCommand`. Its own
  question stays open. Only this device's asks are seen; across devices the timeout
  ends such a wait.
- **Notices a running parent gets.** Its direct child is blocked in `thread ask`, and
  the parent is busy with something else (`interaction/notice.rs`). If nothing
  covers the question yet, it is put into the parent's running turn as
  `[Pockymoe wake: your delegates are waiting for your answer]`, with each asker,
  the question ID, subject, text and the command that answers it. Nothing has to be
  registered. Only a real `thread ask` counts, never a message's kind or wording.
  - *Limits*: questions are gathered for 2 s; one notice has at most 5, each with 240
    characters of text; notices to one thread are at least 30 s apart.
  - *When*: the parent is open, running and may be prompted, and has no approval or
    question for the owner open. And `AgentRuntime::notice_slot` names a place: only
    for a harness version on which the insertion was checked with the real CLI to
    cancel no tool, leave an open approval alone, and stay in the turn. These are
    native Codex from 0.178.0 (`turn/steer` with the expected turn) and native Claude
    Code from 2.1.356 (a user message with priority `next`, and only while the main
    agent works, not while it idles beside background tasks). Supporting `steer` is
    not enough, so ACP harnesses, DSH and Antigravity take none.
  - *Otherwise* the question waits for the parent's next `thread wait`, the next
    opportunity in the turn, or the turn's end.
  - *Once*: a claim (`promptedAt`, `inserting` in the ask record) is committed before
    the harness is written to. A certain refusal takes it back. If it is unknown
    whether the harness took it, also after a crash in between, it is not sent again:
    the mail gets `noticeUncertain`, and the next turn's start names it as a question
    that may not have arrived. Exactly-once cannot be promised across a crash.
- **One report per turn.** A delegate that mails its own `result` as its last act
  and then ends its turn would be reported twice, by that mail and by the automatic
  turn notification (`--notify-on-complete`). A notification that arrives within 60
  seconds of a `result` from the same sender is stored with `supersededBy` naming
  that result, so it starts no wake, no reminder and no unread count; `inbox read`
  and `inbox list --all` still show it. A notification never supersedes another.
- **A harness that died.** A session whose adapter process has exited (crashed or
  killed while idle) no longer counts as loaded: the next turn resumes it in a new
  process. Before, every later turn wrote to the dead process and failed (`Broken
  pipe`, `Codex fork bridge closed`) until the Supervisor restarted. If the new
  process cannot start either, the queued work stalls as described above. A stalled
  delegate's wake line leaves out its last closing message, which belongs to an
  earlier task.
- **Nothing to wait for.** `thread wait --wake` registers nothing (`registered:
  false`) when the wake would fire at once: all delegates have settled, or one
  stalled or is blocked on something the caller was not shown. The receipt is what
  `thread wait` returns, in the turn the caller is still running. Questions the
  caller was shown and has not answered do not fire a wake; the receipt of a
  registered one lists them in `unansweredQuestions`. `unstartedTasks` names each member holding an unread
  `task` from the caller in its inbox, the usual cause (the task was mailed, not
  queued), and `next` says how to resend it.
- **Listing and cancelling wakes.** `thread wakes` (`wakes`) lists the caller's
  pending wakes of both kinds; `--cancel WAKE_ID...` or `--cancel-all` deletes them,
  and a cancelled wake never fires. A thread manages only its own wakes. A mail wake
  also expires: `--expires-in SECONDS` (`lifetimeSeconds`; default 24 hours, at most
  7 days) is stored as `expiresAt`. When it passes with no matching mail, the worker
  drops the wake and leaves a passive `status` note "Mail wake expired" in the
  caller's inbox (no turn of its own; the ordinary reminder applies), so mail that
  never comes cannot hold one of the three wakes forever.
- **Mail wake.** `inbox wait [--kind K] [--from-thread ID|DEVICE/ID] [--in-reply-to
  ID] --wake` (`inboxWake`) registers a one-shot `cli:wake:CALLER:ID` record with
  `kind: "mail"`, the filter and the ids of matching mail already waiting. Matching
  mail the caller was not shown yet is not skipped: the command returns it in
  `messages` and registers nothing (`registered: false`), in the same transaction
  that would store the wake, so an answer that came first is not missed. It needs the caller's identity and watches only its own inbox. It
  shares the 3-wake cap with delegate wakes. The worker fires it when matching
  unacknowledged mail it has not seen arrives, from this or another device, and
  delivers it like a delegate wake (steered into a running turn that takes steers,
  else one queued continuation with origin `system`): `[Pockymoe wake: mail you
  registered a wake for has arrived]`, a line saying the mail adds information,
  then up to 5 previews (`- KIND "SUBJECT" from NAME [ADDRESS] · message ID` and 600
  characters of text) and how to read, acknowledge and reply. It does not mark the
  mail read, only `promptedAt` (below). `pendingWakes` lists it with `kind: "mail"` and `mail` (`from` with
  names, `kinds`, `inReplyTo`); `members` repeats the local senders so a Web client
  that predates `kind` still lists them. Delegate wakes have `kind: "threads"`. The
  composer bell counts a mail wake as one entry and lists it as "Waiting for mail
  from NAME" (or any mail, or a reply).
- **One channel per message.** A message reaches its recipient one way, the first of:
  the command it is blocked in (`thread wait`, `inbox wait`, `thread ask`), a wake it
  registered, a notice in its running turn, the start of its next turn. While such a
  command runs, wakes and notices leave it what it will return; when it ends, they
  look again. A `thread wait` that saw all members of a delegate wake settle drops
  that wake. Whatever carries a message marks it `promptedAt` in that inbox; what was
  prompted or read does not fire or appear in a mail wake, is not quoted by a
  delegate wake, is not delivered by `thread ask` and gets no delayed reminder. A
  delegate wake whose blocked members wait only on questions already shown is not
  ready on them: it waits for the member to settle, stall or ask something new. Each
  scan fires delegate wakes before mail wakes, so a question both match arrives once,
  quoted in full with how to answer it. A report whose mail was shown another way
  while it was written is written again.
  A queued (not yet started) wake report or ask prompt keeps a
  `cli:prompt-mail:PENDING` record of what it carries. When it would start, mail its
  recipient handled meanwhile (acknowledged, superseded, expired, or answered with a local
  `--in-reply-to` reply; a reply to another device's mail counts once acknowledged)
  is cut out of its text; with none left, a report that says nothing else (a mail
  wake, an ask prompt, a delegate wake that fired only on those questions) is
  deleted without a turn. A delegate wake dropped that way is registered again,
  unless the caller already has one on the same delegates, so the caller still
  hears when they settle; at the wake cap the report is delivered, trimmed, instead.

## Delegate questions in task history

A registered delegate wake captures the caller's original task turn and any
questions that caused the wake. That association follows the durable queue
entry into the accepted execution turn. A wake steered into a running turn is
already part of that task's turn and reads there as a one-line **Delegate wake**
notice. The Web timeline nests contiguous
continuations under the original task's steps, with a secondary fold titled by
the delegate name and question subject. Opening that fold loads the full
question and that round's execution history; opening the parent task alone does
not fetch all continuation details. Viewing a question does not acknowledge or
answer its inbox record.

Result notifications from a registered wait have a separate **Delegate wake**
label and bell icon; the row leads with its chevron. The collapsed row names
the triggering delegates; expanding it lists each source as one row (name, a
localized execution state and the first line of its closing report) that opens
to the whole report, set at the size of a reply in every theme, then **Work after
wake** above the receiving agent's execution history. While the wake is folded,
what the agent answered after it stands under its row: its first four lines with
a fade, opening in place, so a folded wake never hides the answer. What the
reader sent into a wake turn while it worked (steers, added prompts) stands there
too, in time order with that answer and drawn like a turn's added prompt (marked
with the time it was added). Opened, the wake shows both inside its work where
they happened, like prompts added to any turn: a steer reads before the work it
asked for, and nothing below the row repeats them. The last wake's answer of a
finished task is the task's closing answer below the wakes and shows once; while
the task works, it stays in its wake. A folded task lists the steers under its
work line. A steer just delivered into a
running wake turn shows there at once: the row adds the reader's messages the
summary already has to the detail loaded for that turn, which does not hold them
yet. Only the wake prompt the
Supervisor wrote is never shown as the reader's. `idle` means
execution ended, not that the task succeeded. The UI reads reports from the
original wake envelope when older devices supply only state metadata, and shows
an explicit missing-report message if no report was included.

The physical execution turns and their billing remain separate. The task header
adds known usage and costs across its visible continuations; an unknown cost is
not treated as zero. The latest active progress or final reply stays outside the
fold; each earlier wake's answer shows under that wake's row. Pending
human approvals remain accessible outside the folded history. A new human task
is a display boundary. If pagination has not loaded the parent, a continuation
has its own question fold until the parent arrives.

For older registered wakes, history reads can project this association from
the system wake envelope, saved inbox questions and local delegate lineage.
This does not import lost messages or rewrite old execution records.

Long human prompts use a six-line text preview, bounded by 600 Unicode
characters, 160 words or eight explicit lines. Expand/Show less controls reuse
message disclosure state and keep the scroll position anchored. Attachments
remain visible in the preview, and Copy always copies the complete prompt.
A message's time and Copy appear on hover, or when it is tapped on a phone, at
its bottom right edge (a prompt's row end in the Terminal pack, never over its
❯). They sit on a translucent, lightly blurred chip of the message's surface,
so they stay readable while the text under them still shows, and nothing moves.
A file path in a message becomes a link once the file is found in the
workspace; a found path stays linked while the page re-renders.

When a turn fails, its prompt carries a red mark, and tapping the mark shows the
error under the prompt (the readable message first, then the raw text). The
thread page does not repeat that error above the thread. A reply that only
repeats the error, such as the one Claude writes for an API error, is left out of
the transcript. Claude's "<synthetic>" model name for that reply does not replace
the model that ran.

## Substantial answers during work

The timeline keeps substantive agent answers at their chronological positions,
with separate folded work sections before and after them. Explicit final replies
remain visible. When ACP does not distinguish answers from progress, an agent
message qualifies at 600 Unicode characters, or at 300 characters with a Markdown
heading and three paragraphs, or with a three-line Markdown table. This is a
presentation heuristic, not a completion signal. Short progress still uses the
latest-update preview. Once a turn has finished, its answer is what shows: the
narration before it opens on about 240 characters each (each expands), and past
three such answers only the last two show, the earlier ones and the work between
them folded into one "N earlier answers" line that opens in place. Wakes from
background tasks and native sub-agents are rows of the work around them, never
lines of their own: a run counts them (🔔N) and wakes in a row read "Woken N
times", each listed when opened. Lazy history summaries preserve qualifying answers;
commands and their outputs continue to load on demand.

A working turn reads open and stays short: the run of operations it is in shows
its rows and its first small edits, and each earlier run folds into one line of
counts and duration once narration or another run follows. An operation joins
its run when it starts and stays its last row while it runs, so finishing it
changes only its mark and the transcript does not move (a command the harness
reports twice before it settles shows once). A run being worked in shows its last
eight rows and never merges reads or wakes into one row; folded by the reader, it
keeps the operations still running in sight under its line. When the turn ends,
its work folds into the work line ("Worked for 10s · ✓4 ✕1 · edited 1 file +2 −1";
counts are icons with numbers, explained after the pointer rests on one for a
moment, or in place on a tap on a touch screen, where the tap does not fold the
line; failures read in the failure color). On a phone the edits shrink to "±N" so
the line stays one row. Opening that line shows the narration with each run folded; opening a
run lists its operations. A folded turn with several answers shows the work
between them as one counted line; tapping it opens that stretch alone, under the
line (its narration, its last run open), while the rest of the turn stays folded.
A folded turn shows the prompts that started it above its work line and the
prompts added while it worked below it, so opening or folding the turn never
moves what is above the line, and every toggle stays where it was clicked. The file counts on the work line are the single place a turn's file changes
appear (no separate pill under the turn). They come from the harness's
`fileChange` items. Clicking the file count unfolds the files in place, with the
first few small diffs open; there is no per-turn view in the Git dock. Command and tool output never opens by itself, and a row loads its
output only when clicked. An opened command row shows the whole command (up to
five lines, then it scrolls) whenever its title was cut. Clicking an output, diff
or code block opens it in a floating viewer, and command rows carry a copy button;
the viewer key sits in a gutter of the output box, and a code block's copy key in
its head row beside the language, so neither covers text. A Markdown table scrolls
in its own box: an edge with more columns past it fades and names how many, a tall
table keeps its header row in view, and a figure with its unit ("0.42 ms") never
breaks across lines. A workspace file link reads like a path (mono, a file glyph,
dashed underline); a web link carries ↗. A picture that cannot load keeps its
description beside the placeholder.

Durations read the same everywhere in a thread: "39m 24s" in English, "39 分 24 秒"
in Chinese, hours without seconds; token counts use K/M/B, so "m" is only ever
minutes. A turn whose model has no API price shows its token total instead of a
price, and an unknown speed is left out rather than shown as a dash.

Each turn opens with a head line above its prompt: a mark with the time the turn
has worked (a dot, green and pulsing while it works; a red diamond when it failed,
an amber square when it was interrupted) and the cost control, which opens the token and price breakdown. On a wide screen (640 px and
up) the same line goes on with the rest; on a phone tapping the head opens it on
one more line under it: the start time (tapping it adds the date), the model, shortened
("claude-opus-5-5" reads "opus 5.5", "gpt-6-astra" "6 astra"), with its reasoning
effort, the combined output speed, and how many prompts were added while it worked.
Tapping the speed shows how many model calls the turn made and the time to first
token, prefill and decode speeds (see [account composer](account-composer-shortcuts.md)).
While the turn works the head already shows the speed so far, from the model calls
whose output has been reported; its details say so, and their call count includes
the call in progress. A prompt added while the turn
worked carries a merge mark and its time above it. Waiting for a wake and running
background agents show as small moving marks (an hourglass, a bot with its count)
whose wording is in their label.

A working turn's footer starts with three still dots in the theme accent while
output arrives; they turn muted after five quiet seconds and hollow after twenty,
when a wide screen adds "3 min without new output" (a long command is work, not an
error, so red stays for failures). Tapping the dots says when progress last came.

An ended turn that recorded nothing opens to say so, then why in one readable
sentence (usage limit reached, model unavailable, server error, connection lost),
with Retry, which sends the reader's own prompt again, and the original error
folded under "Original error". An interrupted turn's reason mark sits beside its
amber "Interrupted" on the work line, in amber; its bubble leads with the readable
sentence and keeps the raw error in small type. A turn that ran no tools shows its
time as a quiet note without the dashed rule of a work line that opens.

Above the first loaded turn one centred row offers "↑ N earlier turns" while more
remain; each step loads ten turns. A search result opens its turn, waits until the
turn's work has unfolded and lands on the matching message itself, held in place
while anything above it settles. Search excerpts show a message's words without
Markdown marks or link targets.

Settings > Preferences > Text size (12–22 px, 16 by default, stored in this
browser) scales the conversation and the prompt as a whole in every theme pack,
whatever sizes the pack gives them: the host sets `--chat-zoom` (size ÷ 16) and the
conversation's content and the prompt field are zoomed by it, so lines still wrap
at the same width and the prompt still opens when its text no longer fits on one
line. Settings, menus, the toolbar and buttons keep their size.

A toggle stays where it was clicked while what it opens or closes changes size,
so it can be clicked again in place; the timeline does not jump to its end. An
opened turn keeps its work line at the top, and an opened long message keeps
"Show less" just above the composer. A task from another thread on this device
links to that thread, named by its title when the page knows the thread (by its
short ID otherwise, and always for another device's). A workspace link brings its file or folder near the top of
the file tree; a link to a file that is not on the device shows its path instead
of an error.

A sub-thread (a thread another thread created) opened on its own has one line
pinned above its conversation: a branch mark, "Sub-thread · from" and the title of
the thread that created it as a link, that thread's workspace when it is another
one, and Back to parent at the end; on a phone the workspace is left out and Back
is an icon. The line takes its own row, so it stays while the conversation scrolls
and covers no message. It names only the direct parent. A parent that is gone, or
that the reader may not open, reads "Parent unavailable" without a link.

A photo or file in a prompt, while it is written and once it is sent, is a small
tile: the file's page glyph in its kind's color with its extension (PDF, ZIP, …),
or the photo's thumbnail, over its name shortened to its start, end and extension.
Tapping a tile opens a card with the full name, the kind and size (or, once sent,
where it is), and what can be done: view a photo full size, open a sent file in
the files view, or remove it from a prompt being written. A prompt folded to one
line shows each tile as a one-line chip.

Selecting text inside one message of the conversation (a reply or a prompt)
offers a small two-part pill, **Add to chat** | **Ask in side chat** (the second
part only where the pane offers side chat, through the quote scope's
`onAskInSideChat`). With a mouse it floats just above the selection (below it when
there is no room), follows it as the conversation scrolls and goes when it leaves
the view; Tab from the selection reaches it, ←/→ move between its parts and Esc
puts it away until the selection changes. On a phone it docks just above the
composer: the system's own selection menu takes the space by the selection, and
browsers give pages no way into that menu. It shows only while something is
selected.

**Add to chat** puts the quote where the caret last was in the prompt (the
composer remembers it while the selection takes focus away), or at the end when
the prompt never had the caret, as a small numbered tile (❝1) with a space on
either side; a caret inside another tile's text goes after that tile. With a
keyboard the caret follows the quote; a phone keeps its keyboard down so more
passages can be picked first.

The prompt's quotes stand as one chip at the composer's top, **2 annotations**,
with ⓧ to remove them all (asked first only when one has a comment). Pressing
the chip, or resting a mouse on it, opens the list above the composer: each quote
numbered with its first words on one line (a code quote shows `file:line`), its
comment under it, ✏️ to write or change the comment in place and 🗑 to remove the
quote.

Pressing a quote, in that list, as its tile in the prompt or as its mark in a
sent prompt, goes to the passage: the conversation brings the message into view
(opening its folded turn, and first loading the turn when it is older than the
loaded history), marks the passage with the quote's number and keeps it in view.
A quote still in the prompt offers its comment there (**Add an optional
comment…**, 🗑, **Cancel** / **Save**; Enter saves, Esc cancels); a sent quote
shows its comment, if any. On a phone that card sits on top of the composer and
rides above the keyboard. The mark goes with Esc, a press elsewhere, or when the
passage scrolls out of view. A quote whose message cannot be shown (history that
could not be loaded) opens its card instead: who said it and in which turn, the
passage, and the comment editor while it is still in the prompt.

A line of a diff takes a comment the same way, in the Git panel and in the
finished edits of the conversation: the **+** on the line under the mouse or in
focus, or its number on a phone, opens the comment right under the line, and it
waits in the prompt as one more annotation. Shift+click takes several lines. The
comment stays under its line until the prompt is sent, and pressing it in the
prompt goes there: to the note in a diff that is open, else to the line in the
Git panel, else to its card with the file and lines.

**⋯** on an annotation, in the list or under its line, sends it to another
thread, or all of them at once. The chosen thread opens beside this one and the
annotations wait in its composer, to be read over and sent there; they leave this
prompt once they have arrived. They stay here if that thread cannot be opened.

Sent, the passages go first and the prompt keeps a reference where it quotes
them, so order and position survive and the model cannot take a quote for the
person's own words:

```
<pockymoe-quotes>
<quote id="1" from="assistant" turn="12" comment="why twice?" ref="TURN_ID/ITEM_ID">
the passage (at most 2,000 characters; a longer one keeps its start and end)
</quote>
</pockymoe-quotes>

About [QUOTE 1]: …
```

A quote's comment is the optional `comment` attribute (`&`, `"`, `<`, `>`
escaped as entities, a new line as `&#10;`); a code quote adds `path`, `start`
and `end`, and `side="old"` when the lines are removed ones, numbered as before
the change. Quotes are numbered in the order the prompt refers to them; one removed
from the text is not sent. The text is all there is, so history read back from a
harness, forks, exports and another agent reading the thread see the same quotes
and comments. The conversation shows the prompt's own words with a numbered mark
where each quote is; queued prompts show ❝1 in their place.

Entering a thread always shows its conversation: the files view opens only when
asked for (the Files button or a file link), and is not restored from the last
visit. Opened over a split, the files view keeps the split beside it and closes back
to it; opened after the split was closed, it leaves the split closed. Where the files view sits beside the conversation, the start of its tree's
toolbar has window controls as on a Mac: the red one closes the view and the amber
one minimizes it. Minimized, the tree stays as a strip at the right edge and the
editor folds into a small tab on the strip's left edge; that tab, the amber control
or opening another file from the tree brings the editor back.

An item's menu in the tree (its ⋯ button) lists short one-line actions: Download,
Copy relative path, Copy absolute path, Rename, Delete and Properties. Properties
shows what a file manager does: the kind, the folder it is in, the size (and a
loaded folder's item count), when it was created, modified and last opened, its
permissions and whether it is read-only or a symbolic link. The device's tree
listing reports the times and permissions; an older Supervisor leaves them out
and says so.

On a phone, the file list and file viewer have a one-field prompt at the bottom.
It edits the same draft as the composer, so text typed in either shows in the
other, and sends it to the thread the files belong to, like Send in the composer,
together with any files already attached in the composer.

On a phone (under 640 px wide) the controls sit at the bottom for one-handed use.
The top bar shows only status: the device monitor, the subscription usage windows
(such as 5h and 7d; tapping them shows the details), how many conversations are running on the account (a threads mark with a live dot and
the count, "running" where there is room), the connection and notifications.
Tapping the count opens a sheet with those conversations, each with how long it has
run, then the finished ones that were opened before and not read since, and
a way to all threads. It counts every running thread of the devices the
navigation reads, also ones never opened, by conversation.

An agent thread is never listed on its own. Wherever one appears (this sheet,
the sidebar, the drawer, the thread sheet, the tab bar, notifications), its
conversation's root comes with it and the agent threads fold under the root's row;
the root's dot says when its agent threads run. Notifications from agent threads
sit under their conversation's title. The composer (or the files prompt)
and a row under it form one bottom panel; the row holds the current thread,
Chat / Files / Terminal and More. Tapping the thread, or swiping up anywhere on
the panel, opens a sheet with the workspace's threads (the current thread's group
first, then running and unread), recent threads and New thread; notifications
stay on the bell. More holds search, the shortcut star,
Left-handed and the thread's sharing, automation and split controls; a row fixed
at its bottom holds the thread map, the workspace drawer, Home, Back and Settings,
so they show without scrolling. A window a tool in More opens (native subagents,
automations, split view, sharing, export) rises as its own sheet over a scrim,
never inside the tool grid. Dragging a sheet down from the top of its list
closes it. The row stays while typing, right above the keyboard. On a phone the
composer shows one line of a longer prompt until the prompt is focused; it then
opens to its full height, also while a dictation or an IME's underlined candidates
are still being composed, and stays open through its own buttons, the row, menus
and the keyboard closing. Only tapping the conversation (not scrolling it) folds
it back to one line, as does emptying the prompt. The page never zooms on a
phone: focusing the prompt does not zoom it in, and neither a pinch nor a double
tap zooms it; images and the thread map keep their own pinch zoom. The tap that opens it only
opens it: if the open layout puts a button (send, the model, attachments) under
the finger, the rest of that tap does not press it. A split pins its two conversations in the
thread's place in that row: one tap brings the other forward, and tapping the
shown one opens the thread sheet.

The workspace drawer shows
shortcuts (folded until opened), **This workspace** (at most half the height) and
right after it recent conversations elsewhere; each part scrolls on its own. The
fixed footer keeps **Manage devices** (local mode: **All workspaces**) beside
**Thread map** as the lists scroll. There is no Chat button
in the drawer: Terminal and Files in the top bar toggle back to the conversation.
The desktop sidebar lists the same way, with the thread map on its rail. **This workspace** lists a conversation wherever its root or any of its agent threads works. Expand the root to see all visible members, including closed ones. During a refresh the last list stays visible when available. A spinner marks the count while the list loads. With no previous list, only the spinner appears. Once the device returns its list, **Other agent threads** groups [surviving threads](workspaces.md#closing-and-deleting-threads) separately. Expand it to see their names and open their transcripts. A running or waiting thread is indicated even when the group is folded. A thread working elsewhere shows its workspace label. The same conversation takes only one open tab across workspaces. A workspace share lists only the threads available to that reader. With no shortcuts, the Shortcuts section is one line with a star and "Starred threads appear here". Row menus are ⋯ everywhere. Shortcuts keep the account's own order:
drag one with the mouse, long-press and drag on touch, or press Alt+↑/↓ on a
focused shortcut. The order is saved with the account (relay
`PUT /relay/account/workbench/shortcuts`, `favoriteOrder` in the workbench
snapshot; this browser's storage in local mode), so every device lists shortcuts
the same way. Until the first reorder they list by recency; a new shortcut goes
last.

On the desktop the tabs are the conversations the reader opened, like an
editor's files: opening one adds its tab after the active one; ✕ (or a middle
click) closes it, and closing the open one moves to its neighbour (or home when
it was the last). They are kept in this browser (`pockymoe.open-tabs.v2`) and, when
signed in to a relay, [in the account](#tab-sync),
however many there are, and can be dragged into another order. Every window of
the browser shows the same tabs: a change is made to what the windows last
saved, and a change that a save in the same instant overwrote is made again
(`apps/supervisor-web/src/lib/openTabs.ts`). The list of earlier versions
(`pockymoe.open-tabs.v1`) is read, never written: its tabs are taken over once,
and one closed since does not come back. [Folders](#tab-folders) keep tabs
together. Deleting a conversation closes its
tab, with its agent threads, everywhere on the page at once; deleting the open
one moves on as closing its tab does (to the workspace's list when it was the
last), and deleting an agent thread from inside its conversation returns to the
conversation. A conversation deleted elsewhere (another browser, the CLI, an
agent) leaves the tabs when its device confirms it is gone: a tab missing from
its device's thread list is asked about at most every five minutes, and an
offline device, a timeout or a refusal keeps it. Recent chats kept in this
browser (local mode) drop a deleted thread the same way. A tab held and pulled down onto the
conversation opens split: while it is held, both halves say what a drop there
does (the half under the pointer deepens); on the right it opens as the split, on
the left it becomes the conversation and the open one moves to the right. Esc
cancels the drag. A file opened with **Open in tab** (its ⋯ menu in the file
tree) gets a tab right after its conversation's and covers the conversation's
width; it moves, closes and is remembered with that conversation, and the address
names it (`?file=`), so a reload or Back returns to it. Unsaved edits are asked
about before its ✕ closes it. Phones have no tab strip and do not offer it. Switching tabs, to another device's conversation too, keeps
the page in place (the app is never remounted for another device: its plugins
and capabilities swap in, from what it answered last) and shows the conversation at once: a conversation read in this visit is
shown as last read and refreshed quietly, and once a conversation shows, the
other open tabs (up to 11, any workspace) are read one by one in the background.
Each tab's agent threads are a small robot and count right after its icon, on
the tab's own background. The count is every agent thread of the conversation,
closed ones included; its name says how many run ("8 agent threads, 2 running"),
and the robot takes the running colour while any does. Recent chats in the sidebar therefore
start folded; shortcuts and **This workspace** start open, and every fold is
remembered (`pockymoe.sidebar-sections.v1`). The sidebar's width follows a drag
on its edge (200–420px, Arrow keys on the focused edge, double-click resets;
`pockymoe.sidebar-width`). Its lists scroll against the very edge, rows are
compact, and each row's menu is a vertical ⋯ shown when the row is pointed at
(always shown without hover). Phones keep the tabs of the current workspace.

#### Tab folders

A folder holds open conversations of any device and takes one place in the
strip: its name, how many it holds and one status mark for all of them (waiting,
then running, failed, unread). Clicking, right-clicking or the menu key opens
its menu: the conversations, each opened with a click and closed with ✕, a middle
click or Delete, with its agent threads folded under it (→ and ←), then **Rename
folder** and **Ungroup folder**. The open conversation's tab and its file tabs
stand beside the folder while it is open and go back when another opens.

A tab's menu has **Add to folder** (the folders, and **New folder**), for a
conversation in one **Move to another folder** and **Remove from folder**.
Ungrouping closes and deletes nothing, and a folder whose last tab was closed
stays. Folders are one level deep. Drag a thread tab to the middle of another
tab and pause until the grouping cue appears. Release to name a folder for
both conversations. Cancel the name dialog to keep the original tabs. Drop
on a folder the same way to add the conversation to it. Quick drops and drops
at the edges reorder tabs. Moving into the chat area switches to split view
targets. Press Esc before releasing to cancel the drag.

A conversation is filed by its device and root
thread, so a new title or agent thread does not move it. One opened from a
conversation in a folder gets its tab beside the folder. **Close other tabs** and
**Close tabs to the right** act on the tabs kept together (one folder's, or those
in none), and closing the open conversation moves to its neighbour there first.

On a phone the folders are sections of **Open threads** in the thread sheet, the
open conversation's unfolded; each section's ⋯ renames or ungroups it, and a
row's ⋯ files its conversation.

#### Tab sync

Signed in to a relay, every browser of the account shows the same tabs and
folders. **Settings → Preferences → Thread tab sync** switches one browser to
**This browser only**: its folders stay shared, and its tabs outside folders
become its own, backed up to the account separately. The choice belongs to that
browser. Local mode, the tour's sample device and a host's embedded UI upload
nothing and do not show the setting.

- **What is sent.** A tab's device and root thread, title, subtitle and agent,
  and each folder's name and order. The relay can read them
  ([metadata](account-key-trust.md#threat-model)). The current page, the split
  view, addresses and open files stay in the browser. Open-file lists for threads no longer in the tab strip are kept for up to 200 threads.
- **Changes made apart.** An offline browser keeps its changes and sends them
  when it reconnects. Once more than 200 changes accumulate, the browser combines those still waiting to be sent. A write still awaiting acknowledgment keeps its identity. Every write names the revision it was made from. When
  another browser wrote first, the relay refuses it with the latest tabs, and
  the browser makes its change again on those instead of replacing them.
- **Closing is not deleting.** Closing a tab or ungrouping a folder leaves the
  threads alone. Only a deletion confirmed by the device is recorded as
  permanent. From then on the relay drops that thread from every write, so an
  offline browser or a restored layout cannot bring its tab back. An offline
  device, a refusal or a timeout is never taken for a deletion.
- **Tabs from before sync.** The browser's earlier lists name no account, so only
  tabs the signed-in account is known to reach are taken over by themselves: on
  its own devices, or in its recent threads or a device's thread list. The
  setting counts the others under **Earlier tabs in this browser**. **Import**
  asks each tab's device: readable threads are added, deleted ones dropped, and
  those offline or refused stay in this browser, not uploaded. The earlier lists
  themselves are never changed.
- **Back from this browser only.** The browser shows the shared tabs again
  without merging its own into them. Its backup stays in the account and returns
  when the browser switches again.
- **Another browser's tabs.** Clearing a browser's data, or moving to another
  device, loses the ID its backup is kept under. In **This browser only**,
  **Find another browser's tabs** lists the other backups by a few titles and a
  count. After a confirmation it adds the tabs this browser does not have. It
  replaces nothing, leaves the backup as it is, brings no open files, and skips
  threads that are deleted, already in a folder or not accessible to the account.
- **Limits.** 1,000 tabs in the shared strip or in one browser's own list, 200
  folders, 20 browsers with their own tabs (the one unchanged for longest gives
  way; its tabs remain in the earlier layouts) and 512 KiB for all of it. A
  change beyond the size or counts is refused whole: what was saved stays, the
  browser keeps the change, and the setting says that sync is paused until some
  tabs are closed.
- **Earlier layouts.** **Restore an earlier layout** in the same setting lists
  the layouts in use during the last 30 days, and asks before restoring one. The
  newest 20 are all kept, older ones one per hour for two days and then one per
  day, within 4 MiB. Restoring is a change like any other, so the layout it
  replaces stays in the list. It is available once this browser is synced, and
  is refused when the tabs change meanwhile. A browser with its own tabs restores
  the shared folders and its own tabs, not the shared tabs or other browsers'.
  A folder missing from the layout is ungrouped, and its threads stay open.
  Thread contents are not touched.

A relay without this feature leaves the tabs in the browser, and the setting
says so. Code: `apps/supervisor-web/src/lib/tabSync.ts`,
`apps/supervisor-web/src/components/TabSyncSettings.tsx`,
`crates/relay/src/workbench_tabs.rs`.

This workspace's conversations keep an order of their own, the same in the
sidebar's **This workspace**, the phone's tab bar and its thread sheet: a mouse drags
one once it moves, a touch after resting still for 0.7 s (the item sinks under a
deepening tint, then lifts; the sheet does not slide away meanwhile). An agent
thread stays with its conversation. The order is kept in this browser per device
and workspace (`pockymoe.workspace-order.v1`); new conversations follow it by age.
A conversation's agent threads are a small robot and count inside its row that
opens them below it (the same count and name as the tab's, in the row's soft text
colour); the row keeps its place, and the thread sheet keeps its height
and scrolls rather than growing upward. Both sections of the thread sheet fold.

On the desktop the tabs row is the only bar: search at its left (Ctrl+F opens it,
⌘F on a Mac, where Ctrl+F stays the text field's and the terminal's key; the
terminal and code editors keep their own find, and in the file tree the same key
opens the file filter; the open field covers the tabs), then the tabs, New thread and the thread tools, with the
connection and notifications at the right. The sidebar switch, Back and Forward
moved to the rail under the brand, which leads home. The thread tools menu holds
the thread's actions, then its panels (agents, automations, plugins, split); it
stays mounted while closed so the windows they open live on, and keeps clear of
the screen edges. Phones keep their top bar; it and the tab bar never start a text selection, so a
long press there only drags a tab. The drawer follows a sideways drag, with or
without the one-handed layout: rightwards from anywhere in the left 40% of the conversation or
the files opens it, leftwards on it or on the dimmed page closes it, and so does
a tap outside. Browsers cannot keep the screen edge from the system back gesture
(Android gesture navigation, Safari's swipe back), so a drag that starts on the
very edge belongs to the system; starting a little further in opens the drawer.
Rightward drags on code blocks that can still scroll back, on the composer panel
and in the terminal are left to them, as are leftward drags on the right side.

Settings > Preferences > One-handed phone layout (on by default, stored in this
browser) turns it off and restores the previous top bar, thread tabs, composer
usage and split switches. Its Hand choice (also More > Left-handed) mirrors the
panel for the left thumb: More, the views, Send, the turn strip, the files
prompt's send button and the thread sheet's New thread move to the left.

Above the composer, at its right edge, one strip holds only what can act: at the
end of the conversation just previous turn; away from it previous turn, next turn
and a labelled "Latest" in an accent tint (not Send's fill). A phone shows only
"Latest", and only away from the end. On a wide screen the conversation fades out
under the floating composer instead of showing cut lines below it. A long reply
folds behind "Show all (about N more characters)" with a right-pointing chevron;
an opened message's "Show less", a small translucent chip at the left with its chevron pointing up, rides just above the composer's own box
(6px), or just above whatever stands over the composer at that spot (the turn
strip, the composer's corner marks, queued prompts). A reply longer than 1,200
characters opens folded at that length.

The compact model menu shows reported context use and capacity in thousands of
tokens below the reasoning controls. Missing readings show a dash. Picking a model
or a reasoning effort keeps the menu open, so the other can be set right after.

Thread loading uses a quiet spinner and placeholder lines until the initial
conversation is ready, including the secondary split pane. Expanding deferred
execution history shows an inline spinner until that request settles. Reduced
motion disables these animations. The thread tools toggle opens a dropdown
under it instead of a second row: its head is the workspace path (shortened in the
middle, with copy) and the thread's name beside its shortcut star; below are the
thread actions (share as link, sharing permissions, download transcript, and port
mappings on remote devices), each an icon with its name. Arrow keys move through it,
Esc or a press outside closes it, and an action closes it before opening its window.

## Thread map

The thread map shows every conversation on the account's devices at once: devices
hold workspaces, and each workspace holds the conversations started in it. A
conversation that visits multiple workspaces still gets just one tile. Every agent thread is folded into its
conversation's root thread, closed ones and ones working in another workspace
included, and its time and tokens count on that conversation's tile. An agent
thread still linked to a missing root has no tile. Find it in **Other agent threads**. A thread's area grows with
its turns (as 1 + √turns, so a long thread does not crowd out the rest). Its fill takes one of five light steps toward
the accent by how long its turns ran in the last 24 hours (none, up to 10 minutes,
an hour, three hours, more), light enough to read the title on; themes may set
`--thread-map-heat`. Running threads have their own color (orange; themes may set
`--thread-map-live`): a ring and a pulse that rises quickly and fades slowly, a
halo outside the tile and a glow in from its edge, so it shows on any fill (a still
ring under reduced motion). Devices and workspaces with agents running inside take
that color on their edge and in the dot by their count. A running thread, or one
whose agent threads run, weighs at least as much as a long thread, so it and its
workspace and device get room; a block too small for everything in it still shows
the agents running there (up to four), with the rest counted under them. A small mark names its agent: the theme's art for that agent where a pack
has it, else a colored monogram.

A tile shows what its width and height leave room for, and leaves out the rest:
its title (one to three lines); the thread's age as a pie that fills and warms from
cyan (today) through blue, violet and amber to bronze (older than three months),
with the age in words on a wide tile; the agent and model with "running" or when it
was last active; the person's latest prompt; the turns, the time all its turns ran
and the time they ran in the last 24 hours (side by side, stacked on a tall narrow
tile, or "69 turns · 25 h total" on one line); the tokens and API price of all its
turns, the price opening the same breakdown as a turn's; and the last 24 hours hour
by hour as bars, each full when the thread ran the whole hour. Small tiles keep the
agent mark and title, the smallest only their color. Device and workspace bars and
the map's summary add up the API price. The summary (threads, running, price)
counts the level shown: all devices at the top, else the device or workspace in
view; a thread opened up into its agent threads counts as its workspace.

A tile with agent threads folded in has a small robot button with their count (all
of them, as in the sidebar and the tabs); it opens
the tile up: the thread keeps a bar on top (tapping it folds them back, its arrow
opens the thread) and its agent threads
fill the rest, each a tile of its own. The map zooms, and every level answers:
tapping a device's or workspace's header row (its name, count and price) fills the
map with that block, from any level and growing from where it was; a block too small
to show what it holds opens when tapped anywhere; and a thread's tile opens the
thread wherever it shows. Hovering a tile or its price shows their details at any
level. The path above and the back arrow lead back. Beside each device and
workspace breadcrumb, an arrow link opens the device's workspace list or that
workspace's unselected page; modified clicks retain normal browser behavior.
On touch two fingers
pinching in go up a level, spreading them opens the block under them, and dragging
the map down closes it. A block too small for what it holds folds up. Go to (the list icon) reaches every block of the current level,
however small. Hovering or focusing a block shows its details. The map shows the name of each
owned device as soon as the device list arrives. A slow device has its own
loading area while others are already usable. If a previous read is available,
the map labels its cached tiles until a new list arrives. A failed read offers
Retry. While counts are unknown, the map shows a dash or the loading state.
Threads appear when their list arrives and take their 24-hour sizes and heat
when activity arrives. Workspace names can catch up separately.

It opens from More on a phone, the workspace drawer, the rail on wider screens and
the workspace list's header. In relay mode the map uses the account's device
list and connectivity from `relay/portal`. Offline devices are listed separately.
They contribute no tiles to the overview. Opening one shows its cached threads
when available. A device with an empty list is marked empty. In local mode the
map reads this Supervisor. Shared devices have no map. A host-scoped Supervisor
shows only the threads that tunnel may open. See [refresh intervals](web-live-updates.md#device-presence-and-account-wide-reads).

The Supervisor runs activity and HTTP cost summaries on its bounded history
reader. This leaves the write connection and a reader for short summaries
available during the history scan. For the last prompt it reads backwards
from each thread's newest indexed turn and stops at the first prompt with text.

Each Supervisor reports turns and run time at `GET /api/thread-activity?hours=24`
(1–168, default 24; owner only):
`{ "since", "hours", "threads": [{ "threadId", "turns", "activeMs", "totalMs", "hourlyMs", "lastPrompt", "tokenUsage", "priceEstimate", "pricePartial" }] }`.
`turns` counts every turn the thread ever started, `totalMs` the time they all ran,
`activeMs` the part inside the window and `hourlyMs` that part hour by hour (absent
when zero); `lastPrompt` is the newest prompt with text, whitespace collapsed and
cut to 240 characters; `tokenUsage` and `priceEstimate` add up the turns' tokens and
API price (USD, by kind, at the device's model prices), and `pricePartial` says some
turns used a model without a price and are left out. A turn without a completion
time counts up to now only while it is in progress and its thread runs, so imported
or crashed turns add none. A
Supervisor without the endpoint still appears, with equal areas and no color.

## Switching threads and pages

Moving around keeps the screen steady:

- Home, the workspace list and the workspace drawer navigate inside the app; only
  a modified or middle click opens a new page.
- Opening a workspace from its list, navigation or map uses
  `/threads?workspaceId=…` (under `/devices/:id` in relay mode). It shows an
  unselected workspace with its conversations and their agent threads in the
  sidebar. The main area offers a new thread (the new-thread window, see
  [UI principles §4](ui-principles.md#4-二级窗口)). A phone has no sidebar, so there
  the page itself lists the workspace's conversations (the same rows as the
  thread sheet) under a one-row header with the workspace's name and New
  thread, and the dock shows the workspace's name without a status mark.
  Loading, polling and refreshing never select a conversation automatically;
  the reader opens one explicitly.
- A recently opened thread (the last twelve, per device) shows its conversation
  at once and refreshes quietly. Pressing a thread row starts loading it early; a
  load that finishes within a moment never shows the loader.
- A thread opens at its end without first painting its top; messages on screen
  render their Markdown before the first paint.
- Sending shows on the send key: it turns into a spinner until the request is
  answered, with no tint over the prompt. A prompt shows once, where it goes:
  starting a turn, in the conversation at once; steered into the running turn,
  in the conversation; queued after the running turn, under Queued from the
  moment it is sent. Queued lists only what the Supervisor holds
  (`thread_pending_steers`, `continuation`), so it is the same on every device
  and survives a reload; the page's own copy only bridges the request.
  A steer takes its place in the running turn as soon as the Supervisor marks it
  delivered, without passing through a separate bubble below the conversation;
  the page counts the thread idle the moment its turn ends, so a prompt sent
  right then starts a turn rather than steering into the finished one.
- The files view's tree comes back with the folders that were open, all at
  once: a reload reads them a level at a time, each level's folders together,
  before the tree shows, instead of the tree growing (and jumping) folder by
  folder. A shortened file name shows in full in a small bubble: after the
  pointer rests on it, or while a finger holds it (it goes when the finger
  lifts). The bubble sits over or under the row and never covers the ⋯ column.
- Earlier turns load above what is on screen without moving it: the turn at the
  top of the screen stays where it was through the loading row, the insertion
  and the new turns' rendering. It is corrected only when content changes size;
  the reader's own scrolling (a swipe and its momentum) is never pulled back,
  and a jump to a turn or to the latest ends the hold.
- A turn the reader folded or opened stays that way while the page is open, also
  after leaving the thread and coming back; a search result opens its turn once, and
  folding it again sticks while the thread keeps working.
- Each page load paints the last theme and background before the app starts, so
  a reload does not flash white or the other color mode.

## Terminal scrolling

At a shell prompt the wheel and a finger drag scroll the terminal's own history
(3,000 lines). Full-screen programs (Codex, Claude Code, less, vim) use the
alternate screen, which has no history: there the wheel reaches the program, as
mouse reports when it tracks the mouse and as arrow keys otherwise, and on a phone
a vertical drag does the same, one row per row of travel.

A viewer that opens or reopens a terminal replays its last 256 KiB of output. The
Supervisor tracks the private modes in effect (alternate screen, mouse tracking and
encodings, alternate scroll, application cursor keys, bracketed paste, focus
reports, cursor visibility), clearing them on full or soft terminal resets (`ESC c`
and `CSI ! p`); once older output has been dropped, the replay starts with them,
and it starts at a line or an escape sequence, never inside one. Before, a long
Codex session pushed its startup mode switches out of the replay, so a reopened
page drew Codex in the normal buffer and the wheel never reached it.

Each terminal streams on its own Supervisor output channel so heavy output in one
terminal cannot lag another. If an attached viewer falls behind that terminal's
channel, the Supervisor records the skipped chunk count and closes the socket so
the pane automatically reconnects and replays instead of leaving silent output
holes. The terminal's **Details** dialog (in its `⋯` / tab menu) shows per-terminal
bytes read from the PTY versus bytes delivered to the browser, replay buffer size,
lagged chunk count and a one-click Reconnect action.

## Finding text and opening files in the terminal

Ctrl+F (⌘F on a Mac) in the terminal, Find in its right-click menu or in the
terminal's `⋯` menu opens a small find bar in the pane's corner. It searches the
whole scrollback, ignoring letter case, starts from the newest match on screen and
steps with ↑/↓ (Enter and Shift+Enter); a selected word becomes the search, and Esc
returns to the terminal. It keeps its place while output arrives and counts up to
1000 matches. On Windows and Linux Ctrl+F stays with full-screen programs such as
less and vim; the menus still open find there.

URLs in the output open after a confirmation. Paths open the file in the side
viewer, at the line when one follows (`src/a.ts:12:5`, `(12,5)`, `#L12`,
`", line 12`); a folder opens in the tree. Only files that exist in the workspace
become links, checked for the line under the pointer. The Supervisor sends the
terminal's current folder with its output (`cwd`, on Linux), so a relative path is
read from the folder it was printed in, then from the workspace root; without it,
from the folder the terminal started in. Output replayed after a reconnect is read
from the current folder. Names with spaces and bare words without an extension are
not recognised.

## Terminal clipboard

The terminal follows the usual desktop terminal conventions, adjustable in
Settings > Plugins > Terminal settings (shown while the terminal plugin is
enabled, stored in this browser):

- Ctrl+C copies a selection and interrupts only without one; Ctrl+Shift+C copies
  too where the browser does not keep that shortcut for itself.
- Ctrl+V pastes at a shell prompt and stays a key in full-screen programs that use
  the alternate screen (vim, less, htop); it can be set to always paste.
  Ctrl+Shift+V always pastes.
- Copy on select is on by default: releasing a mouse selection copies it.
- “Allow terminal programs to write to the clipboard” is also on by default and
  stored in the same browser preferences. Mouse-tracking programs (such as tmux
  or vim) can own selection and send OSC 52 instead of selecting xterm text.
  Only attached, interactive terminals accept live writes, targeting `c`, `p`
  or the default clipboard, with valid base64 UTF-8 up to 1 MiB. Queries never
  return clipboard contents; clears, invalid/oversized payloads and recorded
  replay/snapshots are ignored. A denied write keeps only the latest text for
  the next pointer/key gesture in that terminal; a failed retry shows Copy
  failed. Disabling the preference or detaching drops pending text.
- Right-click opens Copy, Paste, Select all, Find, Copy last output and Clear, or can be
  set to copy a selection and otherwise paste.
- A paste of several lines into a shell without bracketed paste asks first, since
  the shell would run the lines one by one.
- On a Mac ⌘C and ⌘V copy and paste, and Ctrl stays with the terminal; the Ctrl+V
  choice is not shown there, and the settings note names the Mac's keys.
- On a touch keyboard the terminal's field takes text as any field does, so input
  methods work (pinyin and other candidates, predictions, autocorrect): the shell
  gets what changed, a composition once it is chosen. Enter, arrows, Tab, Esc and
  modified keys go to the terminal as keys.
- Output replayed on attaching or redrawn from a snapshot answers no queries:
  programs asked for the cursor position or colours when it first ran, and those
  answers must not arrive at a prompt as typed text.

The shell runs with `TERM=xterm-256color` and `COLORTERM=truecolor`, since the
terminal is always xterm.js, and without the variables that name the Supervisor's
own terminal (`TMUX`, `TERM_PROGRAM`, …). Without any locale (a launchd or systemd
service has none) it gets `LANG=en_US.UTF-8` on macOS and `C.UTF-8` elsewhere. A
service-started Supervisor has no `TERM`, and zsh then cannot move the cursor
left, so Delete looked like it typed spaces.

On a phone, xterm cannot be drag-selected, so a long press on the terminal (or
Select in the key bar) shows its lines as plain text in the same place, with the
word under the finger selected; the phone's own handles and copy menu work there,
next to Select all, Copy and Done. Tapping a terminal HTTP/HTTPS link opens
the shared confirmation; native touch scrolling remains on the viewport. Paste in
the key bar reads the clipboard; where the browser does not allow that (plain
http, permission denied) it opens a field
to paste into and edit before sending.

See [Switching harnesses](harness-switching.md) for changing an existing thread’s agent with a preview and portable history.

## Pull request wakes

PR watches deliver a task through the thread queue every time a watched host
reports a relevant change. The prompt names the PR and commands for inspecting
it; it never assumes a merge or check result authorizes an external write.
Watches persist across restarts and are restricted to root threads. See
[source control](source-control.md#watching-a-pr) for hosts and stop rules.
