# Worktree management

Pockymoe records Git working copies separately from the workspace where a
thread was created. A thread can associate with several worktrees, including
linked worktrees outside the workspace directory. Git state belongs to each
working copy; branches and the shared Git object database do not identify its
uncommitted files or index.

## CLI

```sh
pockymoe worktree current
pockymoe worktree create --name fix-login --base HEAD --request-id fix-login-checkout
pockymoe worktree list
pockymoe worktree show WORKING_COPY_ID
pockymoe worktree adopt --path ../existing-checkout
pockymoe command run --worktree WORKING_COPY_ID -- git status --short
pockymoe worktree --thread IDLE_THREAD_ID use WORKING_COPY_ID
pockymoe worktree remove WORKING_COPY_ID
```

`--thread` defaults to `self` and accepts local thread IDs or names. The
authenticated thread credential determines the caller; changing `--from`
does not grant another thread's rights. These operations use the local
Supervisor's CLI transport. `pockymoe guide worktrees` contains the agent
workflow, and each command's `--help` lists its flags.

Creation records an association and returns the working-copy ID and absolute
path. It uses committed HEAD of the source checkout unless `--base` specifies
another revision. It does not copy uncommitted files or change a running
shell's cwd. Use the returned path for native tools, or pass its ID to
`command run --worktree`; `--worktree` and `--cwd` are mutually exclusive.
Creation request IDs allow a retry to refer to the original intent.

`current` submits the CLI process's absolute cwd. `adopt` resolves a relative
path in that process before sending it to the Supervisor. The server verifies
Git identity and access. Registering an existing checkout or observing it in a
tool event does not acquire deletion ownership.

`use` requires an idle thread, releases its loaded harness, and changes the
configured checkout for its next session load. Its response states
`sessionCwdUpdated: false` and `appliesOnNextSession: true`; an existing parent
shell is unaffected. Native session restore can retain directory state, so
actual execution observations remain necessary after loading. Running agents
can use explicit tool cwd immediately without calling `use`.

Removal is explicit and limited to managed working copies. It checks current
users and uncommitted, untracked and ignored files; there is no force/discard flag. Removing a checkout
and deleting its branch are separate operations.
The database upgrade preserves the original ownership of delegate worktrees
created by older Supervisors; selecting or adopting a checkout later does not
grant that ownership.

Git inspection, multi-branch commit graph, rewind and writes are described in [Git](git.md).
The UI uses consistent terms across the Git panel header and commit graph: **Repository** (`仓库`, the main checkout's directory), **Working directory** (`工作目录`, one checkout/worktree of that repository), and **Branch** (`分支`, the checked-out ref or detached HEAD).
The Git panel's commit graph shows a collapsible worktree overview
(**Working directories (worktrees) · N**) with the default branch shown once in
the header as the comparison base, and each live worktree led by its directory
name, checked-out branch, a labelled thread line and labelled default-branch /
upstream / uncommitted figures. The viewing thread's own checkout comes first,
badged **This thread's directory**; its thread line reads **Also working here:
setup and 16 more** and names only the other threads, so the card never reads as
belonging to one of them (**No other thread works here** when there is none).
The other checkouts (ones the thread created for delegates, or only observed)
follow under a toggle, **Other working directories · N**, open by default and
remembered per browser; their thread line reads **Working here:** (or **No thread
works here**). "and N more" opens the full list of those threads on hover or
press, each one opening its thread. Choosing to view a worktree's
changes selects that same working directory in the panel header; thread visibility follows the
caller's existing permission checks. Which threads count as working in a
checkout is unchanged (see [Location observations](#location-observations)).

`GET /api/threads/{id}/working-context` reports each associated checkout's `repositoryPath`, `repositoryName`, `defaultBranch`, and `exists` flag. Directories that no longer exist on disk are flagged `exists: false` and owners can remove stale DB associations (without touching disk) via `POST /api/threads/{id}/git/forgetWorkingCopy`.

## Location observations

The thread's configured checkout and a tool's actual operation location are
separate facts. The runtime records structured command cwd and file locations
when the harness reports them. It resolves Git roots and common Git directories
to identify linked worktrees, rather than assuming that a workspace path
prefix contains every valid checkout. A read in another repository does not
silently move the whole conversation there. Concurrent tools and subagents can
operate at different locations.

Tool evidence is stored in history before a bounded background worker probes
Git. Context can therefore lag the live tool event; overload may skip a probe.
Discovery of an additional working copy emits a thread update.

These observations are evidence, not process isolation. A command's starting
cwd does not describe every directory it accesses through internal `cd`,
`git -C`, child scripts, SSH or container execution. Agent instructions require
worktree lifecycle operations through the manager; arbitrary filesystem and
shell access can still bypass that convention.

## Explorer folders and recent outputs

Explorer starts in the workspace. The device owner can switch to the thread's
worktree, pin or hide a folder, or add an absolute folder path. These choices
belong to that thread. They do not change its workspace, command cwd, Git
selection or share. External folders start read-only. **Allow editing** pins
one folder and enables conditional saves of existing text files on supported
devices. Making it read-only, hiding it or unpinning it revokes that permission.
Replacing the folder on disk invalidates the permission too. Agent suggestions
cannot override these choices. The index and external-folder operations are
owner-only, including for devices with whole-device write grants.

The index combines associated working copies, reported tool locations, file
changes and paths in replies. Shell `cd`, `pushd` and `git -C` are hints, not
proof of the current directory. Discovery samples up to 48 recent items in
each of the last 64 turns, with a 2 MiB text budget. It checks individual
paths on disk without recursively scanning directories or loading thumbnails.
It suggests at most eight additional folders and twelve outputs. Images get
at most four places, two per directory, with a separate file-check budget.
Numbered intermediate frames are suppressed unless highlighted in a reply or
published. Older or unreported files can still be opened from the tree.

From inside its own thread an agent can run `pockymoe files add-root PATH`
to suggest a folder or `pockymoe files publish PATH` to highlight a finished
file. Publishing points to a local file, not an upload or a new sharing grant.

### Deliveries in the thread dock

The device owner sees the most recent 32 explicit deliveries for a thread,
alongside the turn that published them (at the end for an idle thread). The
file button opens the **current** contents; republish after a meaningful change.
`--show preview` requests the rendered view, `--show canvas` a resizable review
surface, `--show source` the file viewer, and `--show card` no automatic opening.
Plain `files publish PATH` suggests an automatic preview only for visual files.
The browser preference on the latest card can limit this to explicit requests or
cards only. History, inferred outputs, background threads and phone views do not
take over the dock. The same open preview can refresh without resetting the canvas
size and zoom. Reopening a sandboxed document may reset its internal scroll.

`--snapshot` additionally keeps a small complete UTF-8 workspace document in the
device database (up to 50 KiB, subject to document limits); use it only for text
safe to retain. No external folders, linked assets or website responses are
copied. Comparison shows the published snapshot beside the current file. Restore
requires confirmation and uses the ordinary conditional save on supported devices.
Rewinding a turn removes its cards and snapshots, not the file on disk.

`files changes src/main.rs` links to the current repository-relative Git change,
not a saved patch. `files schedule ID` links to an existing schedule in this
thread. Neither command performs the action. The Git panel can copy up to 12,000
characters of the displayed patch to the chat draft. Files can add a path or
selected code/Markdown text (up to 8,000 characters). Nothing sends automatically.

For interactive sites see [port previews](port-previews.md). On older devices,
Files and manually opened port previews continue to work without delivery cards.

## Service boundaries

CLI, Web and harness integrations use the Rust worktree service. The manager
tracks working-copy identity, thread association and management ownership;
Git reads use the selected working copy. File and Git access retain existing
authorization checks. Observing an external path does not expand a thread or
workspace share to include it.

`thread create --worktree` remains available for a new delegate. It creates the
checkout before the new session starts; see [thread interaction](thread-interaction.md).

## New thread in its own worktree

The new-thread window's **Where it works** button offers **New worktree** beside
the workspace folder, for the device owner (not for shares or host-integrated
forms). Chosen, it adds two optional fields, **From** (where a new branch starts,
default `HEAD`) and **New branch** (default `agent/NAME`; an existing branch is
checked out as is), and shows where the checkout goes. The thread's session starts
in the new checkout. When the
repository's [worktree setup](source-control.md#worktree-setup) fails, the thread
and checkout stay; the form says so, with the output on its mark, and offers
**Open thread**.

The same layout and branch rules as `thread create --worktree` apply:
`../REPO.worktrees/NAME`, where NAME is the given name, else the title as a
lowercase slug when it makes a valid name (`[a-z][a-z0-9_-]{0,31}`), else the
thread id's first eight characters.

```text
POST /api/threads/start-worktree
{ "workspaceId": "…", "provider": "acp", "agentId": "codex", "model": "…",
  "reasoningEffort": "high", "approvalMode": "yolo", "title": "Fix login",
  "worktree": { "name": "fix-login", "branch": "feature/login",
                "base": "main", "clientRequestId": "uuid" } }
→ { "thread": ThreadDto, "worktree": { "path": "…", "branch": "feature/login" },
    "setup": null | { "completed": true, "output": […] }
                  | { "completed": false, "error": "…", "output": […] },
    "created": true }
```

Every `worktree` field is optional. Retrying with the same `clientRequestId` and
the same input returns the first outcome with `"created": false`; the same id with
different input is a conflict. A request that created nothing (an invalid name,
branch or base, a base given for an existing branch, a workspace that is not a Git
repository) frees its id for a corrected retry. The route is owner-only: every
share is refused (`crates/protocol/src/access.rs`).
