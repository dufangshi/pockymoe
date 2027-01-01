# Side chats

A side chat is a conversation forked beside a thread to ask about it: what a
reply meant, why a step was taken, what a file does. It knows everything the
thread knew when it was asked, runs on its own session, and leaves the thread
untouched. It is saved with its thread and listed under it, never on its own.

## Asking

- **From a quick ask.** Selecting text in a reply offers Ask aside, a
  [quick ask](quick-ask.md), where the thread's harness has one. Its "Continue
  in side chat" opens a side chat that continues the questions and answers
  (`quickAsks`, below). The Web no longer offers a side chat from the
  selection. The shared UI keeps that contract for other hosts: a host that
  fills in `ThreadDetailUiAdapter.askInSideChat` and no quick ask gets "Ask in
  side chat" as the selection pill's second part. That opens the side chat with
  the selection quoted in its composer as a `<pockymoe-quotes>` tile, and
  nothing is sent until the person asks.
- **From the thread bar.** The side chats control (a speech-bubbles icon with the
  count, in the thread tools and the phone's More actions) lists the thread's
  side chats and starts a new one without a quote.

Only the device owner opens, lists and deletes side chats: the routes are owner
only (`grants::owner_only`), and the controls are hidden for a share's
recipients and in host-scoped views. A side chat cannot have side chats.

## How it knows the thread

`POST /api/threads/{id}/side-chats` forks the thread
(`Supervisor::create_side_chat`, `crates/runtime/src/service/side_chat.rs`):

1. The side chat knows the thread's finished turns. A turn in progress is left
   out and keeps running: the thread is not interrupted.
2. On the thread's own harness, the harness forks its session
   ([forks](acp-slash-fork-and-usage.md)). An idle thread forks at its latest
   state; a running one at its last finished turn. Native Codex forks a running
   thread through its app-server and rolls the copy back to that turn; native
   Claude forks at the turn's last reply in a new process, beside the turn. The
   response says `"context": "fork"`.
3. Where the harness cannot (an ACP session busy with a turn, an older adapter,
   a thread without a session), and for another harness named in the request,
   the saved conversation is handed over as text
   ([portable history](harness-switching.md)) with the first prompt;
   `"context": "handoff"`. The side chat's pane says so in one quiet line.
4. The side chat's first prompt reaches the harness behind a side-conversation
   instruction (`[Pockymoe side chat]`): answer and explore lightly, do not
   change files, commit or start long work unless asked, the thread's work goes
   on without it. It is staged like a delegate's role, so the stored prompt,
   history, search and exports keep only what the person typed, and a later
   harness switch carries it in the handoff.

The request body is optional: `{agentId?, provider?, model?, reasoningEffort?,
quickAsks?}`. `quickAsks` (`[{question, answer}]`, oldest first, the latest 20)
are the exchanges of a quick ask the side chat continues. They become its
first turns, after the turns it knows from its thread, and the side-conversation
instruction lists them, so the harness, whose session holds only the thread's
turns, knows them too.
By default the side chat uses the thread's harness, model and effort. In the
Web, the side chat's composer has the usual model and harness picker; switching
its harness there is a [harness switch](harness-switching.md) of the side chat
alone.

A side chat is named "Side chat" until its first question names it: the typed
words without the quoted passages (`question_title`), or the quote itself when
nothing else was typed.

## Where it appears

- **Record.** `threads.side_of_thread_id` (runtime migration 37) names the
  thread; the DTO has `sideOfThreadId` on the side chat and `sideChatCount` on
  the thread (absent when zero). A side chat has no `parentThreadId` or
  `rootThreadId`: it is not a delegate, holds no agent slot or name, and does not
  count in agent-thread counts.
- **Listed under its thread only.** `GET /api/threads/{id}/side-chats` returns
  them, newest first. `GET /api/threads`, `GET /api/workspaces/{id}/threads` and
  `pockymoe thread list` leave them out, so they never show in the sidebar,
  tabs, thread map, running sheet or split picker. Usage statistics count their
  turns as the owner's own, like any thread the person started.
- **Deleted with its thread.** Deleting a thread deletes its side chats and
  releases their harnesses. A side chat's harness session belonged to it alone,
  so deleting it also removes what the harness keeps of it on disk. DeepSeek
  Harness keeps every fork until something removes it, so the fork's
  `$DSH_HOME/sessions/<project>/<id>` directory is removed
  (`AgentRuntime::discard_session_store`). A side chat can be deleted alone from the list
  (confirmed; not while it runs).

## In the Web

- **Desktop.** The side chat opens in the split beside the conversation
  (`WorkbenchReferencePane`), with the split's resize handle, × and Esc
  ([UI principles §4](ui-principles.md)). Its heading is "Side chat"; it has no
  "Make primary", since a side chat stays beside its thread. While the fork is
  made the pane shows "Forking the conversation…"; a failure stays there with
  its reason and Retry. Closing the pane while it forks drops the new side chat.
- **Phone.** The split is a full-screen pane; asking brings it forward
  (`WorkbenchPanels.revealReference`), Back returns to the thread, and the dock's
  pane switch keeps the side chat one tap away.
- **Per thread.** The split shows a side chat only beside its own thread: on
  another thread of the workspace the split stays closed, and it reappears on
  return.
- The side chat's harness is released when idle like any thread's
  ([harness lifecycle](harness-lifecycle.md)).

The CLI has no command to start a side chat; `pockymoe transcript` and
`pockymoe thread status` read one by its ID like any thread.

## Verification

Runtime tests (`cargo test -p pockymoe-runtime side_chat`) cover the fork and
handoff paths, a running thread, the instruction, the title and a quick ask
turned into a side chat; the supervisor
test `side_chats_are_the_owners_and_stay_out_of_thread_listings` covers the
routes and listings. Web unit tests: `useSideChat.test.ts`,
`SideChatsControl.test.tsx`; shared UI: `QuoteScopeSideChat.test.tsx`.
