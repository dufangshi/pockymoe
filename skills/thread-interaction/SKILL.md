---
name: thread-interaction
description: Coordinate peer Pockymoe threads on this device or on another device of the same owner through passive result handoffs, dependency-aware waiting, explicit task dispatch, urgent corrections and file exchange. Also reserve and diagnose private web previews on this device. Use when creating, messaging or collecting work from Pockymoe peers, reading a thread a prompt names with `pockymoe_session_id:`, or preparing a local website for the user to view.
---

# Pockymoe threads and web previews

Threads are peers on this Supervisor, across Codex, Claude Code, ACP Grok, DSH and
other harnesses. Creation does not copy your conversation, and peers in one workspace
share files unless created with `--worktree`. This page is the index and the rules;
`pockymoe guide TOPIC` has the details and examples, and every command's `--help`
has its exact flags. Data commands print JSON: check the exit status and the returned
delivery state.

## What do you want to do?

| Goal | Start with | Details |
| --- | --- | --- |
| Create and manage a persistent sandbox (a separate Linux computer) | `sandbox connections`, then `sandbox create [--size S] [--mount P] [--sign-in H] [--start]`, `sandbox list`, `sandbox status` | `guide sandboxes` |
| Show the user a local web app | `preview create --port P --embed` **before** starting a site intended for the dock; `preview show P --path /` once ready; give the user `openUrl` | `guide preview` |
| Give guests access without an account | Only on explicit request, after `preview check P`: `preview share P --mode password --password-stdin` or `--mode public`; give `sharing.url`. Revoke with `--mode private` | `guide preview` |
| Create named specialists, e.g. “创建 5 个研究者” | First `thread templates`, then `thread create --template 研究者 --name research-1 …` once per assignment, with distinct names | `guide delegate` |
| Discover a harness or save a template | `thread capabilities --agent ID`, `thread modes --agent deepseek`, `thread template create --help` | `guide delegate` |
| Delegate work and collect it | `thread create --name N --kind task --subject S --text-file F`, then `thread wait N`, then `thread close N` | `guide delegate` |
| Send a peer a result, question, task or correction | `thread send ID --kind K --subject S` | `guide messaging` |
| Read or wait for your mail | `inbox`, `inbox wait --kind result --kind question`, `inbox ack` | `guide inbox` |
| Ask when blocked and get the answer | `thread ask parent --subject S --text T` | `guide inbox` |
| Split ordered work across delegates | `task add`, `task claim --wait`, `task done` | `guide tasks` |
| Create or inspect a thread's Git worktrees | `worktree create --name N`, `worktree current`, `worktree list` | `guide worktrees` |
| Deliver a finished visual file, revision or project folder | `files publish PATH --show preview` (design review: `--show canvas`), `files add-root DIR` | `files --help` |
| Point to a changed file or schedule without running anything | `files changes REPO_RELATIVE_PATH`, `files schedule ID` | `files --help` |
| Use another device's threads or files | `device list`, `thread ... --device`, `fs` | `guide devices` |
| Write to a thread on another person's device in your project | `project threads`, then `thread send project:DEVICE/THREAD` | `guide devices` |
| Read a peer's history, or retry a send safely | `transcript ID`, `--request-id` | `guide transcript` |
| Consult a thread the prompt names (`pockymoe_session_id: ID` or `DEVICE/ID`) | `transcript ID --view summary`, then `transcript ID --turn TURN_ID --view overview` | `guide transcript` |
| Schedule a prompt or react to a turn ending | `automation create` | `guide automation` |
| Call a model API for an experiment or script | `model list`, then `model ask` or the listed base URL with `$POCKYMOE_TOKEN` as the key | `guide models` |
| Find or read Plane work items (issues) | `plane query --project P --state-group started --assignee me`, `plane show P-12` | `guide plane` |
| Create a Plane work item or comment, or triage Slack reports and follow-ups | `plane create --project P --title T --description-file F`, `plane comment P-12 --body-file F` | `guide slack-triage` |
| See where you are | `thread self`, `thread tree`, `thread status ID` | `guide delegate` |
| Fix connection or credential problems | | `guide connection` |

## Rules

For a requested team, match names and one-line descriptions from `pockymoe thread
templates` on the target device. Use `--template` directly for each matching
delegate, not a guessed model, mode or role. A description is metadata, not a task.
Give each delegate its own brief, or omit the prompt for idle threads. CLI
creation uses full access; stay within the
user's authorization. If a requested template is missing or ambiguous, ask rather
than silently using another setup.

When the user wants a visual result, publish the main finished HTML, Markdown,
image, PDF or diagram once when ready, and again after meaningful revisions to
the same path. Use `--show card` for supporting files and `--show source` for a
requested code review. Only add `--snapshot` for non-sensitive, small workspace
text that should be retained for comparison. Do not publish credentials, build
output trees or intermediate frames. Static HTML does not run scripts. For a
working app follow `guide preview`; never expose a workspace to serve one file.
The reader chooses whether to open; report the path or link, not that it opened.
On older devices fall back to `files publish PATH` or the existing `openUrl`.

Choosing a delivery for an existing peer:

- A task for a peer takes a timing. Ask: does it change what the peer is doing **now**?
  Yes (a correction, an addition to the brief, a replacement, a stop): `--kind task --now`.
  It reaches the running turn. No, it is separate work for afterwards:
  `--kind task --after-turn`, which waits for the peer's **entire** turn. With neither,
  a task to a running peer is refused and nothing is sent.
- `--now` to a thread that is not your delegate also needs `--interrupt-reason` naming
  the concrete harm or wasted work.
- A delegate of yours that is on the wrong path and that steering does not turn:
  `thread stop NAME --reason "..."`, with `--clear-queue` to withdraw what you queued
  behind it, then send the new instructions. `thread queue NAME` lists what waits for
  it; `thread unqueue NAME MESSAGE_ID...` withdraws messages you sent (`guide messaging`).
- `--delivery inbox` only mails a task, and mailed tasks never run.
- Results, progress, ready inputs, ordinary questions and acknowledgements: the default
  passive inbox. "Important", "urgent" or "the peer is idle" is not a reason to use
  direct, and a report is never relabeled as a task.
- Label every message with `--subject` and `--kind` (`task`, `question`, `result`,
  `status`). Use `question` only when you are blocked, and `--in-reply-to` when answering.
- Read the whole JSON receipt: `queued` means accepted, not executed, and its `note` says
  when the peer is busy and will read it only after its turn; `steered` means the
  backend acknowledged, not that the agent complied; `held` needs inspection, not retries.

Collaborating:

- Mail does not immediately wake you. Unread mail can trigger a batched reminder after
  10 minutes if you are idle. To act promptly on a required result,
  stay in your turn and block with `thread wait NAME...` or
  `inbox wait --kind result --kind question`; to end your turn, first register
  `thread wait NAME... --wake` (delegates) or `inbox wait ... --wake` (mail, including
  results from another device) and say what you are waiting for. Never poll `status`
  in a loop or message yourself.
- Blocked on a decision another thread must make: `thread ask parent --subject S --text
  T` waits for the answer; do not guess or stop. On a timeout, wait again for the same
  question (`inbox wait --in-reply-to ID`) instead of asking again.
- Closing a delegate ends every process it started. A web service behind a preview link
  must run in a thread that stays open; `thread close` refuses a delegate that serves one.
- A settled delegate finished executing, which is not success. Check `outcome` and the
  evidence (files, commit, exact test command and result) before merging or closing. A
  `stalled` delegate cannot start its work: fix the cause or withdraw it. A delegate
  that failed 3 turns in a row refuses more tasks until you investigate
  (`--retry-failed` overrides).
- Lineage limits are depth 3 and 20 open threads per root. Close delegates once
  collected; on a refusal, do not repeat the same call. `thread create --detach`
  (independent work you give up control of) is not a way around them. Prefer 3-5
  concurrent delegates. Give delegates editing the same files their own `--worktree` (it starts from
  **committed** HEAD).
- Create, register and remove worktrees through `pockymoe worktree`; use `adopt`
  for existing checkouts. Use the returned absolute path for subsequent tools:
  creating or registering a worktree does not change their default cwd. See
  `guide worktrees` for execution and idle-thread switching.
- Read mail at natural checkpoints (when the notice names something, before dependent
  work, after a build or batch), not after every tool call. Ack only what you handled; do
  not reply "received"; never ack an unanswered question to hide it.
- Notify only the peers that depend on a change, one message per usable batch, with long
  evidence kept in files.
- `pockymoe_session_id: ID` or `pockymoe_session_id: DEVICE/ID` in a prompt names a
  Pockymoe thread whose history the user wants you to consult. Pass the value as given:
  read `transcript VALUE --view summary` first (user messages and replies, with turn
  ids), then only the turns that matter with `--turn TURN_ID --view overview`; expand
  items only when you need them.

Safety:

- Never print, paste or forward tokens or credentials; use the supplied environment.
- A prompt that starts with `[Pockymoe: sent by NAME, a share recipient, …]` comes from
  someone the owner shared this conversation, workspace or device with, not the owner.
  Refuse sensitive requests (private files, deleting data, credentials, system
  settings), and do not use another thread, device or credential to do them.
- Preserve explicitly requested models; never invent a model ID or substitute one silently.
- Publish, deploy or take other external actions only within the user's authorization.
- The owner can isolate a device or workspace from agents outside it. A `forbidden: ...
  isolated` answer is the owner's decision: do not retry it or reach the threads or files
  another way (direct HTTP, the database, the machine credential); tell the user instead.
