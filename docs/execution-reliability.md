# Execution state, message delivery, and Supervisor ownership

A second Supervisor that opens the same database (for example a test Supervisor inheriting the production `POCKYMOE_DATABASE_PATH`) must never run startup recovery on it, or it rewrites live turns as interrupted while the real Supervisor keeps running them. The UI then mixed live output with an obsolete database snapshot, and a prompt endpoint acknowledged a request before its background admission failed.

## Ownership and state authority

`Database::open` takes a nonblocking OS exclusive lock before migrations or startup recovery. The lock lives as long as the database, resolves symlink aliases, and releases automatically when its owning process exits. The companion lock file is intentionally retained: unlinking it would allow another process to lock a different inode. This coordinates cooperating Rust Supervisors; older versions must be upgraded to participate. Playwright also clears inherited device settings and explicitly supplies both primary and legacy test database/workspace variables.

All supported providers use the common `AgentRuntime::execution_state` contract. The ACP runtime delegates interpretation to the harness adapter, using its existing ACP-owned connection and outstanding prompt request. Standard ACP defines output updates, prompt completion with a stop reason, and cancellation acknowledgement, but not a portable query that reattaches to an outstanding prompt on an unrelated connection. The generic adapter therefore reports running only for its tracked request on a live connection, idle for a connected session without a tracked request, and unknown when the connection cannot be verified. Native read-only extensions can refine this adapter contract without opening a second writer. Transcript timestamps are never treated as proof that a process is running.

Protocol references: [ACP prompt lifecycle](https://agentclientprotocol.com/protocol/v1/prompt-turn), [ACP session setup](https://agentclientprotocol.com/protocol/v1/session-setup).

The Supervisor checks active executions on reads and every two seconds. Observations are serialized with turn admission/settlement and matched against the current turn ID. A running backend repairs stale local status. On Linux, turn admission records the session process ID when Host guardians are enabled. At startup an exact stopped guardian receipt for the thread and its single outstanding turn proves interruption without launching the harness. This settles the turn, not the outcome of its external side effects.

Without proof (including older turns, or when a kill also took out the guardian), a missing completion stays `recovering` with no completion timestamp. Navigation shows unknown rather than running, the timeline shows “Confirming status”, and running totals exclude it. Input remains queued until reconnection confirms a usable idle session. The Supervisor finds out by itself: within seconds of a start, or of losing the harness, it reconnects each such thread in turn, as opening it does, and tries again after 1 and 10 minutes (`confirm_lost_turns`). A closed thread is settled as interrupted without starting its harness, since closing ended it; a thread an update continues is left to that recovery. Reconnecting never resends the uncertain original prompt. It retains the interrupted history and can deliver the user's queued instructions. An adapter unable to establish idle state keeps the task unresolved rather than guessing.

Runtime event streams are scoped to a thread/turn invocation and closed after completion. Late callbacks cannot mutate subsequent turns. Completion is persisted before broadcasting, and persistence failures produce a visible error instead of exposing unsaved output. The UI uses the neutral label “Interrupted”; a terminal status alone does not prove that a user pressed Stop.

Every frame written to an ACP adapter's stdin, including the wait for the stdin lock that sessions on the same process share, must finish within 30 seconds. Control requests then wait up to 180 seconds for their response; `session/prompt` waits without limit. A write that misses its deadline or fails may have left half a frame on the pipe, so the Supervisor closes that connection, fails its pending requests and stops the process; the next turn starts a fresh one. A writer that only timed out waiting for the lock wrote nothing and just fails.

ACP terminal commands keep the newest output up to their `outputByteLimit` (at most 1 MiB) in a ring buffer and report `truncated` once anything was dropped; a cut window starts at a UTF-8 character boundary. A command's exit status is published only after its stdout and stderr reach EOF, for at most 2 seconds after the exit, so a client that waits for the exit and then reads the output gets the last lines. Output from descendants that keep the pipes open longer still reaches the buffer while the terminal exists.

## Durable input

The HTTP prompt endpoint stores the complete input (including images and model/effort overrides) before acknowledging it. Pending rows are also used for first-turn admission, so runtime preflight failure cannot silently erase accepted input. The row is consumed in the same transaction that creates the turn and its user message. Per-thread dispatch serialization prevents concurrent consumers.

For a failed or stalled DSH thread without a live turn, explicitly selecting a model also requests queue recovery. If the previous outcome is unknown, the Supervisor reconnects on the selected route and must observe idle before releasing the queue. It never resubmits the uncertain turn. When the model changes, pending continuations matching the old thread model and its default or omitted effort follow the new selection. A different model or effort stays pinned. The queue and settings change in one transaction under the delivery lock; original request receipts do not change.

`clientRequestId` is a durable idempotency key scoped to the thread. A receipt stores a SHA-256 digest rather than duplicating large image payloads; retrying the same request confirms its original acceptance, including after restart or consumption. Reusing the key with another payload is rejected. Undispatched input survives restart; inputs attached to an uncertain execution wait rather than being blindly replayed. Errors after acceptance leave an explicit delivery error and either the pending input or its failed turn history.

This provides durable acceptance and deduplicated dispatch, not exactly-once external side effects. If a backend connection disappears after a tool changed a file or made a network request, its effects cannot be inferred solely from the transport. Reconnection/maintenance continuation tells the agent to inspect existing state before repeating work.

### Queued messages after a stop or a failure

What a person queued behind a task was written for its result. When that turn is stopped, fails or ends at a usage limit, those messages become `paused` (`service/queue_pause.rs`): they keep their order and wait until the person sends them on, one or all, or clears them. `pausedReason` says why (`stopped`, `failed`, `limit`, `interrupted`). A new message runs normally and leaves them waiting.

- Only messages a person wrote pause. Automations, wakes, delegate and peer tasks and Treer messages go on as before.
- A message sent after Stop was pressed is the next instruction and is not paused. Neither are the words written to refuse a request.
- A Supervisor update or restart is not a stop: it continues the same task and its queue. After a crash, or when the harness went away, the queue first waits for reconnection as described above. If the task then turns out not to have finished, what was queued before it was lost pauses (`interrupted`); a message sent afterwards is the next instruction and runs.
- Choosing a model for a failed DSH thread also sends on what that failure paused.

`POST /api/threads/{id}/pending-steers/{pendingSteerId}/resume` sends one, or all with `paused` in place of the id; `DELETE …/pending-steers/paused` clears them.

### When the allowance runs out

A turn whose error says the account's allowance is used up (`service/usage_limit.rs`; a passing `429 Too Many Requests` does not count) leaves `usageLimit` on the thread detail: the turn, when the allowance comes back, and `resume`. The time comes from the error, else from the harness's allowance report (the last full window to reset), and is looked up again every 30 seconds while unknown.

`PUT /api/threads/{id}/usage-limit` with `{"resume":true}` continues the task by itself about a minute after that time: one Supervisor-written prompt, then the messages that waited for it. It is off until someone turns it on, is stored (so it survives a restart), fires once, and ends when any other turn starts in the thread.

## Manual restart and access

`GET /api/management/supervisor` includes `startedAt`, monotonic `uptimeSeconds`, `processId`, and `canRestart`. Settings displays elapsed uptime and a manual restart action.

`POST /api/management/supervisor/restart` uses the existing independent maintenance worker. It retains the current executable and version, makes no registry request, and performs no package installation. It records the currently running turns, pauses them, persists output, restarts the process, verifies health (and relay reconnection in relay mode), then resumes only the marked tasks in their existing sessions. Existing queue entries and permission settings survive. Update and restart share concurrency guards. User Stop still wins over maintenance recovery.

Through the relay these endpoints are device scoped. Only effective device-owner access is allowed. Thread, workspace, and whole-device sharing grants cannot invoke management operations even when they allow thread control or workspace writes. The UI hides controls on owner-only denial; the relay enforces the boundary for direct requests and encrypted forwarding as well.

## Verification

- Rust workspace tests cover OS locking across processes and symlinks; live state repair and idempotent queued delivery for Codex, Claude, OpenCode and ACP; acceptance before dispatch/restart; uncertain ACP process exit; stale event rejection; persistence failure visibility; and owner-only management.
- Desktop Chromium `e2e/session-state-recovery.spec.ts` sends from the composer, corrupts an isolated status snapshot, verifies repair, queues input, reloads, and verifies exactly one subsequent user turn. The test launcher is deliberately given a hostile inherited primary database setting.
- Component tests cover uptime, restart confirmation, route-bound requests, shared-access restrictions and truthful timeline labels.
- `scripts/test-supervisor-restart-live.mjs` runs only in the isolated Linux machine. It starts the real Supervisor and independent restart worker with deterministic harnesses for all four providers, blocks external registry access, verifies PID change without version change, the original session IDs, queued delivery once, and no restart of an idle thread. This is separate from real ACP protocol fixture tests.
