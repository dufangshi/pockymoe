# Git

Git state is scoped to a thread's selected working copy; `workingCopyId` selects
an associated checkout and omission selects the configured one.

## Git panel

The Git entry on the workbench rail (on a phone, the top bar or the dock's More
sheet) docks a Git inspector at the right of the conversation, which
stays usable beside it; Files and the isolation inspector share that dock. It
follows the open thread and shows that thread's title.

The header uses two lines:

1. **Location line:** explicitly names **Repository** (the main checkout's
   directory name — a menu when the thread has touched more than one
   repository, with the workspace's repository first and marked, and other
   repositories under "Also touched by this thread" / "此线程还在这些仓库里工作过"
   with their paths) and **Working directory** (which checkout of that
   repository the panel inspects and acts on — a menu scoped to that repository
   when it has more than one checkout, showing bold branch or "Detached HEAD
   \<sha\>" / "游离 HEAD \<sha\>", a middle-truncated path chip relative to the
   repository's parent, and "This thread" / "Default branch" / uncommitted count
   badges, sorted primary first then by last use; directories that no longer
   exist appear last, greyed, labelled "Directory missing" with a **Remove**
   action when the owner can forget them via `POST .../git/forgetWorkingCopy`,
   or hidden when read-only). When a thread has one repository and one checkout,
   neither is a menu: just the labelled names. Beside them sit the searchable
   branch picker (`current` / `remote` / `default` badges, `↑n ↓n` counts,
   inline branch creation), short HEAD ID with a copy button, **Details** (`ⓘ`)
   and refresh. Switching checkouts immediately updates the header, shows a
   list/diff skeleton, keeps the active view (**Changes** / **History** /
   **PR**) while rebinding PR/History to the new checkout, resets the Changes
   scope to **Uncommitted changes (working copy)**, and surfaces any failure or
   timeout as an inline error with **Retry** (never an endless spinner). Details
   shows the repository name, the copy's absolute path, whether it is the
   primary copy and how it was found (a configured checkout is not labelled),
   the path and time of a recent operation elsewhere, and that selecting a copy
   changes this view only. When the latest tool location is in another working
   copy, one line names that copy and the time, with **View** (`View that copy`)
   to switch to it; while that copy is shown the line says the latest operation
   was here.
2. **Action line (owners):** one context-aware labelled split button chosen
   from repository state — **Commit…** (or **Commit** when a message is filled)
   for a dirty tree, **Publish branch** when clean without an upstream,
   **Pull ↓n** when behind, **Push ↑n** when ahead, **Sync ↓n ↑m** (fast-forward
   pull then push, stopping on a pull failure) when diverged, **Up to date**
   (disabled, with last fetch time when known) when clean and synced, or
   disabled with an `ErrorMark` reason when detached or not a Git repository.
   Its `▾` menu (`useMenuKeyboard`) lists every named action (**Fetch**,
   **Pull**, **Push** / **Publish branch**, **Stash changes**, **Pop stash
   (n)**, **New branch…**), keeping unavailable actions visible, dimmed and
   paired with `ErrorMark kind="unavailable"` reasons. Progress, brief success
   confirmation and failure `ErrorMark`s stay on the action line.

Below the header, a three-way segmented control (`product-segmented`) picks
between **Changes** (default), **History** and **PR** (only when the PR slot is
provided). Inside **Changes**, a scope dropdown chooses **Uncommitted
changes (working copy)**, **Latest turn**, earlier turns (**Turn N**, each with 24-hour time
and `+a −b`), or **Compare with \<base\>** (defaulting to the repository's default branch — or its upstream when already on it — with a searchable branch/ref picker reusing `/git/branches` and `useMenuKeyboard` that also accepts tags or commit SHAs, and notes that tracked uncommitted changes are included while untracked files are excluded). Arriving from a turn's **View in Git** selects that turn.

In **Uncommitted changes (working copy)**, one file list holds two collapsible groups —
**Staged Changes (n)** (with bulk Unstage all) and **Changes (n)** (including
untracked files, with bulk Stage all and Discard all…). A remembered **Flat list /
Tree view** toggle (`pockymoe.git.fileView`) switches both uncommitted and read-only
file lists between a flat list and a compacted collapsible folder tree. Each file
takes one line: status letter, middle-truncated name (`MiddleName`), separate
rename origin (`← old_name`) and middle-truncated directory (`MiddleName`, never
`direction: rtl`), `+a −d` (or "Binary"), and icon actions (open file, discard,
stage/unstage, plus `ManagedObjectMenu` `⋯` / context menu) revealed on hover or
keyboard focus on a computer and always visible on touch. Arrow keys move through rows,
Enter opens the diff and Space stages or unstages. The commit box sits with the
list outside its scroll (above it at dock widths of 720px or more, pinned at
the bottom on narrow docks and phones): a self-explanatory message textarea
("Commit message — describe these changes; leave blank to generate with ✨")
with an embedded one-shot **Generate** (`✨`) button whose tooltip and accessible
name state the resolved generation source from `GET /api/source-control/settings`
(`Codex`, `Claude`, or the configured upstream connection and model; `git/commitMessage`
passes `all: true` when nothing is staged and returns `{message, source, status}`),
and a split submit button (**Commit N files**, **Commit all N files** when
nothing is staged, or **Amend last commit**, with **Commit & push** and
**Amend** in `▾`). When the message is empty, the reason ("Write a commit
message first") is shown as visible text below the button; after generating, a
quiet line shows which source generated it ("Generated by …") with a **Change**
link that opens Device settings → **Source control**. Discard always asks for
confirmation; writes during a running turn ask once while that turn is running.
Shares retain read-only inspection.

In a narrow desktop dock (under 720px), the file list caps at 40% height (with
a collapse toggle and drag-resize handle) above the combined diff, and picking
a file opens it full-pane with Back; on a phone (under 640px), the list and
bottom commit box appear first and choosing a file opens its diff with Back;
from 720px, the commit box and file list sit beside the diff (**All diffs**
returns to the combined diff).

The diff area (shared across every scope) has a one-line sticky toolbar:
the file's `PathChip` and `+a −d` on the left, and icon toggles on the right —
previous/next file and open file on desktop, a two-state **Unified / Split**
toggle, **Wrap long lines** (default on in narrow docks under 720px), **Find in
diff** (inline bar with match count and prev/next, also `Ctrl/Cmd+F`), and a
`⚙` menu (`Ignore whitespace`, `Collapse files by default`, `Copy patch`, and
`Open file`). Selecting a file or toggling `Ignore whitespace` keeps the previous
diff visible until the new diff finishes without sending an extra `git/status`
request. Diff lines display old/new tabular line numbers in both unified and split
views (matching the transcript's inline diff), pad the `+`/`-`/` ` marker column
apart from code text, and are syntax-highlighted with the shared Shiki
highlighter and theme palette (`syntaxThemeFor`, honoring CSS syntax tokens for
theme packs), inferred from each file's extension and tokenized per hunk across
old and new sides separately so multi-line constructs keep accurate grammar
state while added/removed backgrounds stay intact; visible files highlight first
and oversized file diffs (>800 lines or >80 KB) are skipped with a note. Diff
preferences stay in `pockymoe.git.diff`. Multi-file diffs
use a sticky per-file header (collapse chevron, status letter, path, `+a −d` or
Binary, copy path, open file), and renamed files show `old → new` in both
multi-file and single-file views. Hunk `@@` headers stay quiet with small
stage/unstage and discard icon buttons at the right end (revealed on hover or
keyboard focus on desktop, always visible on touch); when `Ignore whitespace` or
truncation disables hunk writes, a quiet inline bar explains why (with a quick
button to turn off `Ignore whitespace`) and hunk headers show the short reason.
With wrap off, unified diffs scroll horizontally inside the diff box and split
columns contain their own horizontal scrolling without left/right overlap or page
scroll. Hover or focus a line gutter's `+` button (click for one line, drag or
Shift+click for a range, long-press on phones, or drag-select code text) to open
the **Quote in thread** dialog (`file:N` or `file:N–M`) and **Add to message**
into the normal composer (`<pockymoe-quotes>`), confirming arrival in both the
diff panel (with a **View message** jump on phones) and the highlighted
`file:line` composer chip.

**History** renders the multi-branch commit graph (`GitGraph`): a collapsible
worktree overview (**Working directories (worktrees) · N**, persisted in
`pockymoe.git.worktreeList.open`, opening as a bottom sheet from **Worktrees
(N)** on phones under 640px), scope filters, inline text search (single clear
button, labelled match count, switching to a compact lane-free filtered list
without dangling SVG curves), and virtualised SVG lanes. The header bar shows the repository's default branch once as a clickable
comparison-base pill (**Base branch \<default\>** with upstream counts) rather
than mixing worktree-less branches into the worktree strip. Each worktree card
is led by its directory name and checked-out branch (`MiddleName` with hover/tap
full-name and `PathChip` detail card), highlights only the viewing thread's
working copy as **This thread**, shows the thread(s) actually working there
(`AgentChip` link + static `StatusMark`, or **No thread**), labels all three
comparison figures explicitly (**vs \<default\>**, **Upstream**, and
**Uncommitted**), offers a `⋯` menu (**Copy branch name**, **Copy absolute
path**, **Open thread**, **View changes in Git**), and explains the bases in a
one-line legend underneath. Horizontally scrolling strips in the Git panel
(worktree cards, filter chips, multi-ref commit badges, and narrow view tabs)
share `useHorizontalWheelScroll` / `HorizontalScrollStrip`, translating vertical
mouse-wheel motion into horizontal scroll while passing wheel events through at
the ends, with theme-token fade edges and `‹ ›` arrow buttons when overflowing.
Graph ref badges on multi-ref commits stack on a dedicated strip above the
subject rather than hiding refs behind `+N`, show full names on hover and focus
with lane-matched badge colors, and commit detail popovers turn merge parent
hashes into clickable jump links. On phones (under 640px), commit rows use a
two-line layout with the full-width subject on the first line and refs, relative
time, short SHA, and details button on the second. Clicking a commit opens its
files and diff in place with a Back button (noting `vs first parent <sha>` on
merge commits), keeping the graph mounted underneath so its scroll position and
selected commit highlight return intact. Clicking an uncommitted row or a worktree card's
uncommitted file count opens **Changes → Uncommitted changes** for that working
copy when it belongs to this thread, or displays a banner naming the other
working copy with an **Open thread** link. Against older Supervisors that do not
serve `/git/graph`, **History** falls back cleanly to the flat paginated commit
list without an error mark. Committing, pushing, pulling, syncing or switching
branches refreshes the graph.

In a **Turn** scope, a single **Restore…** button opens a modal dialog
explaining both restore points (**Restore before this turn** and **Restore
after this turn**) with a live preview of affected files, confirmation and
Undo. A turn without a recorded snapshot shows a translated explanation without
a load error. A turn's file changes are shown in one place — the turn's work
line in the conversation — with a disclosure chevron and a quiet **View in Git**
button right on the summary line (moving to the first expanded file row once
unfolded) to jump to that turn here. **Edit from here** under a
user message rewinds the conversation, optionally restoring files, then returns
the prompt and downloadable attachments to the composer. Replacing an existing
draft asks first; queued messages require an explicit discard choice. A file
rewind returns an Undo notice. External effects remain. A restore refusal
disables the file option and explains why.

The panel refreshes when opened, on thread updates and on request; it does not
poll.

The endpoints are `GET /api/threads/{id}/working-context` and
`GET /api/threads/{id}/git/{status|diff|commits|branches|graph}`. `diff` takes `area`
(`worktree`, `index`, `branch` with `base`, or `commit` with `base` set to the
commit). Git reads accept a
`workingCopyId`; leaving it out selects the configured checkout. They require
the existing linked-file permission, so a conversation or workspace share does
not gain access to associated external worktrees. Older Supervisors show the
feature as unavailable until updated.

`GET /api/threads/{id}/git/graph` returns a read-only multi-branch commit graph
for the repository of the selected working copy. Query parameters are
`workingCopyId`, `refs` (`all` or `current`, default `all`), `remotes` (`0` or
`1`, default `0`), `limit` (default `200`, max `500`), and `cursor` (an opaque
token for incremental paging). Commits (`oid`, `parents`, `subject`, `author`,
`authoredAt`) are returned newest-first in `--date-order` (parents always follow
their children, excluding hidden `refs/pockymoe/` checkpoint refs). `refs`
lists `HEAD`, local branches, relevant remote-tracking refs, and peeled tags
with `oid`, `current`, `upstream`, `ahead`/`behind`, `isDefault`, and distance
from the default branch. `workingCopies` lists the repository's live worktrees on the device with `id`,
`path`, `branch`, `head`, uncommitted `dirty` counts (`files`, `additions`,
`deletions`), and the visible threads actually working in each checkout (from
each thread's `worktreePath`, dominant working-context observations when unset,
or managed/adopted worktree ownership — never defaulting to the viewing thread
for unrelated worktrees); `repositoryRoot` gives the main worktree path (scoped
to visible worktrees for share recipients) so the UI can display repo-relative
directories. Threads are filtered through the caller's existing read permissions
so share recipients never learn of other threads or private worktrees. When a
device does not implement `/git/graph` (404/501/unknown action), the Web UI
falls back to the flat `/git/commits` list.

Each Git command, on the host or in an environment worker, has fifteen seconds
in total, including the closing of its output pipes, and keeps at most 512 KiB of
output. A command whose descendant keeps a pipe open after Git exits fails at
that deadline; the command is stopped rather than awaited.

## Turn checkpoints and restore

The runtime captures a turn's start before sending its prompt and its end when
the harness settles, including failed and interrupted turns. Snapshots copy the
index to a disposable index, add tracked and untracked changes, write a tree and
create hidden refs under `refs/pockymoe/checkpoints/THREAD/TURN/COPY/PHASE`.
Ignored files are excluded. The user's index, HEAD, branch and stash stay intact.
An unavailable checkpoint records its reason without failing the turn. The newest
200 checkpointed turns per thread are retained; deleting a thread removes its refs.

`GET /api/threads/{id}/checkpoints` lists availability and file/line counts.
`GET .../git/diff?area=turn&turnId=...` compares start and end. When HEAD moves,
dirty files at either boundary and locally authored commits count; clean imported
merge changes do not. Merge conflict resolutions use Git's remerge diff.
Every diff area accepts `ignoreWhitespace=1`.

`POST .../checkpoints/preview` accepts `{turnId, phase: "start" | "end",
workingCopyId?}` and returns a file list plus a patch. Preview hashes the current
files with a disposable index; it takes no thread claims and creates no commit,
undo ref or safety snapshot. It remains available while harnesses are loaded or
busy. `restore` accepts the same
body, captures a safety snapshot first, then restores tracked and untracked
nonignored files. It returns `undoId`; `undo` accepts `{undoId}`. Undo itself
creates another safety snapshot. Restoring never changes the user's index.
Restores refuse an active thread or another running/loaded thread using the copy.
If a harness operation still holds the current thread, restore and undo return
`409 checkpoint_busy` before writing; the Web UI retries that refusal once after
750 milliseconds, then shows the reason if the operation is still busy.

`POST .../rewind` accepts `{turnId, restoreFiles, dropQueued?}`. It removes the
selected user turn and later journal turns, returning the prompt and attachment
paths to the composer. Queued prompts require explicit `dropQueued: true`.
Rewound turns retain spent usage in device and automation accounting. Automation
receipts, activity notes and fork lineage survive; conversation search drops the
removed turns. Restore writes only changed paths, preserving other file mtimes.
Checkpoint file/line totals are stored at capture for inexpensive listing.
History uses native rollback when supported, then a session fork; an unsupported
backend returns `unsupported_rewind`. With files, the start checkpoint is restored
and `undoId` is returned. External effects such as pushes, messages and delegates
are retained.

## Git writes and generated messages

`POST .../git/{action}` supports stage, unstage and discard (`paths` or `patch`),
commit (`message`, `amend`, `all`), branchCreate and checkout (`name`), fetch,
pull (`mode`: `ffOnly`, `rebase`, `merge`), push (`setUpstream`, `forceWithLease`),
stashPush (`message?`), stashPop (`index?`) and forgetWorkingCopy (`workingCopyId`,
owner-only cleanup of a stale DB association whose directory no longer exists on disk). Writes return `{status}` and emit
`ThreadUpdated` with reason `gitChanged`. A running thread requires
`confirmRunning: true`. No force push is inferred. Network commands disable
interactive credential prompts and use a 120-second deadline; local commands
use 15 seconds and cap output at 512 KiB. Hunk writes require current patch context.

Status includes upstream, ahead/behind, conflicted paths, the current operation
and stash count. `GET .../git/branches` lists local and remote branches;
`GET .../git/stashes` lists stash entries for the owner.

`POST .../git/commitMessage` returns `{message,source,status}` from a one-shot generator.
It uses staged changes, or a disposable index when `all: true` and nothing is
staged, plus recent subjects as conventions. It never prompts the thread's session.
`GET`/`POST .../git/textSettings` reads/saves device settings: `source` (`auto`,
`upstream`, `codex`, `claude`), `connectionId`, `model`, and `instructions`.
Generation requests may override those fields. Automatic selection uses a saved
connection, then an installed one-shot harness. Generation has a 60-second deadline.

Writes, checkpoints, rewind and generation settings require owner access.
Conversation, workspace and device shares cannot invoke these operations.
Existing Git reads retain linked-file access rules.

## CLI

```sh
pockymoe checkpoint list
pockymoe checkpoint diff TURN_ID
pockymoe checkpoint restore TURN_ID --phase start --preview
pockymoe checkpoint restore TURN_ID --phase end
pockymoe checkpoint undo UNDO_ID
pockymoe thread rewind self --turn-id TURN_ID --restore-files
```

Checkpoint commands accept `--thread` and `--working-copy-id`. CLI operations bind
to the authenticated local thread, like worktree management; a peer credential
cannot acquire another thread's file-write rights.
