# Workspaces: added, last opened and order

A workspace is a folder on a device that Pockymoe lists threads in. Every list
of a device's workspaces shows them in one order and says when each one was
added and last opened.

## Created and last opened

- **Added** (`createdAt`) is when the workspace was added to the Supervisor,
  not when the folder was created on disk. The card says 「添加于 3 个月前」 /
  "Added 3 months ago", with the same verb as 「添加工作区」.
- **Last opened** (`lastOpenedAt`) is the last time the device's owner opened
  the workspace or any of its threads:
  - the owner's page opens the workspace's thread list (`/threads?workspaceId=…`
    calls `POST /api/workspaces/{id}/open`), or
  - the owner's page displays one of its threads. The Web and the desktop
    client report the threads they display over the Supervisor socket
    (`thread.view`, the same report that keeps harnesses loaded,
    [harness lifecycle](harness-lifecycle.md)). A tab that comes back after
    being hidden for a minute, or a reconnect, counts as opening again.
- These do not count: agent activity (turns, delegates, schedules), CLI reads and
  `pockymoe attach` (a Treer workload, not a person opening the workspace),
  Treer-scoped pages, and share recipients' visits.
- Writes are throttled per workspace. Within a minute of the last recorded
  open, more opens are not written (`OPEN_MARK_INTERVAL`,
  `crates/runtime/src/service/workspace_opens.rs`). The throttle is kept in
  memory, so a Supervisor restart may write once more.
- A new workspace starts with no last-opened time (「尚未打开」). Before opens
  were recorded, the Supervisor stored the creation time in `last_opened_at`.
  A stored value equal to `created_at` therefore reads as not opened, with no
  migration.

The card shows both facts on one muted line of relative times
(「添加于 3 个月前 · 上次打开 2 小时前」). Hovering shows the exact times. A tap
or a click (touch, keyboard) switches the line to the exact times and back.

## Order

Pinned workspaces always come first. The rest follow the order chosen in the
switcher above the list (`WorkspaceSortMenu`):

| Order | Rule |
| --- | --- |
| 最近打开 / Last opened (default) | Newest last open first; never-opened ones after them, newest added first |
| 添加时间 / Date added | Newest added first |
| 名称 / Name | By name in the reader's language, numbers in numeric order |

Ties fall back to the name. The choice is kept per browser
(`localStorage` key `pockymoe.workspaceSort.v1`) and applies at once to every
list of a device's workspaces: the Workspaces page, the new-thread window's
workspace field (which also preselects the first workspace in this order) and
the split/thread picker's workspace rows (`lib/workspaceOrder.ts`). The
sidebar's thread list keeps its own drag order.

## Removing a workspace

Removing a workspace (`DELETE /api/workspaces/{id}`) deletes the threads that
work in it, as if each were deleted alone: running turns stop, harnesses are
released, the history goes in the background and usage stays in the statistics
([harness lifecycle](harness-lifecycle.md#deleting-a-thread)). Files on disk are
not touched.

An agent thread belongs to the workspace it works in, not to its conversation's.
One that works in another workspace is kept with its transcript. When its parent
is deleted it moves under its nearest remaining ancestor; without one it becomes
a top-level thread of its own workspace, its agent threads stay under it, and it
takes a copy of the conversation's task board. The change is made in the same
transaction as the removal (`crates/runtime/src/service/workspace_delete.rs`).

## Closing and deleting threads

The device stores workspace and thread records in SQLite. A thread has a
`workspace_id` and separate `parent_thread_id` and `root_thread_id` links.
A worktree can therefore have a different workspace from its parent.
**This workspace** shows a conversation wherever a visible member works.
On a device with a complete list, **Other agent threads** holds older threads
that still point to a missing root and closed threads that became roots when
their parent was removed. They remain accessible without inflating the
conversation count. Open, independent threads (including those started with
`--detach`) count normally. Grouping neither deletes nor rewrites transcripts.

- `thread close` releases the delegate and retains its data. Use
  `thread list --children --all` to include closed delegates.
- `thread delete` only removes an eligible direct child. It refuses a child
  with queued work, a running turn or children of its own.
- Deleting an individual thread from the Web removes its side chats too.
  Remaining local delegates follow the same rule as workspace removal.
  When several become independent roots, each task board is a separate copy.
  Their original creator IDs remain part of their history.

If a thread arrives during workspace shutdown, removal stops with a conflict.
Review the updated list before retrying. Threads already stopped may need to
be resumed.
