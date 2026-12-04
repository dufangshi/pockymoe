# Source control hosts

Settings → Source control manages device-local Git host sign-in and writing
instructions. Rescan checks workspace remotes, GitHub/GitLab CLI accounts and configured hosts. GitHub
uses `gh api` or `GH_TOKEN` (`GH_ENTERPRISE_TOKEN` for Enterprise); GitLab uses
`glab api` or `GITLAB_TOKEN`. Forgejo/Gitea accepts a saved token (`GITEA_TOKEN`
also works). These three are the supported hosts: Bitbucket and Azure DevOps
remotes and links are refused, and settings saved for them by older versions are
ignored.
Self-hosted services are configured by hostname and host kind. HTTPS is required
except for loopback Forgejo fixtures. Saved tokens use the upstream key store's
private atomic file writer; API responses contain only `hasToken`, never tokens. Host API
authentication and Git SSH/HTTPS transport credentials are separate.

Thread tools → Linked PRs and issues shows the thread's links and watch status.
The Git panel's PR view uses a fixed header and browse toolbar above one
scrollable dock body (at every dock width and on phones). It lists linked PRs
(enriched with title, state badge, and check mark) and issues, accepts manual
links, browses host items with a per-browser state filter (`open`, `merged`,
`closed`, `all`; default `open`, showing the active state and item count), and
creates PRs or issues. "New pull request" pre-fills the current branch as head
and the default branch as base (folding "Stack on PR" under Advanced options),
pushes the current branch if it has no upstream, and only offers "Publish
repository" when no remote exists; "Cleanup suggestions (N)" appears when merged
worktrees are detected. The "All pull requests" list icon opens the device-wide
PR list in place inside the dock without leaving the thread; opening the
standalone `/pull-requests` page is an explicit "Open in new page" control with
an external-page icon. Opening any linked or browsed PR enters the single
unified `PullRequestReview` view directly (with Edit title & description,
Watch/Unwatch, and Create worktree in its `⋯` menu; merged and closed PRs show
explicit state badges with no conflict claim and no enabled merge, review, or
reviewer controls; all five review tabs keep their labels visible at every width;
on phones, opening a PR collapses the outer Git header to a one-line back bar).
Update title/body, comment, ready-for-review, auto-merge and guarded merge
depend on the host. A merge requires the head SHA the caller reviewed. GitHub,
GitLab and Forgejo receive the expected SHA in the host write itself.

GitHub and GitLab support issue list/search/show/create/comment. Forgejo supports
basic issues. Unsupported operations return an error instead of guessing a host
capability. Linked items belong to a thread and are removed with it. Creation
links the result automatically; completed `gh pr create` and `glab mr create`
command output also supplies links. Local agent CLI credentials can use only their
own thread; shares and remote peers cannot access the owner's host sign-in.

`pockymoe pr --help`, `pockymoe issue --help` and `pockymoe guide pr` describe the
agent interface. Use `--item-url URL` to address an already linked item in another
repository. `pockymoe pr work-on NUMBER` fetches the host PR ref (including
fork heads on GitHub/GitLab/Forgejo), creates a managed worktree and opens an idle
thread there. It does not change the caller's shell or harness directory.

## Watching a PR

`pockymoe pr watch NUMBER` saves a watch for a root thread. The Supervisor polls
active watches every two minutes and delivers changes through the existing
thread queue. Watches survive restart and stop on PR merge/close, thread close or
delete, explicit unwatch, eight consecutive read failures, or ten consecutive
comment-only wakes. Changes include failed checks, required checks passing, new
comments/reviews from others, conflicts and merge-queue removal. GitHub reads
required checks, inline review comments and the merge queue through GraphQL.
GitLab and Forgejo use their REST summaries; older Enterprise servers fall back to REST.
REST summaries do not provide
the same required-check and merge-queue detail as GitHub GraphQL.
One watch is active per thread. Starting another replaces the previous watch.

## Pull requests page and review

Workspaces → Pull requests (`/pull-requests`, `/devices/ID/pull-requests`) lists the
PRs of every repository this device knows: the remotes of its workspaces (fork
upstreams included) and repositories of linked PRs. The state (open, merged,
closed, all) is read from the hosts; involvement (authored, review requested),
review decision, checks, drafts and repository narrow the same list, and the
search box accepts `author:`, `label:`, `-label:`, `draft:`, `is:draft` and
`review:`. Sorts: merge readiness (approved and passing first, drafts and
failing later), updated, newest, oldest, largest, smallest. The last filters are
kept per browser; saved views are kept on the Supervisor
(`/api/source-control/pull-request-views`), so every browser of the device sees them.

An open PR shows Conversation (description, reviewers, comments, reviews, review
threads with Reply and Resolve), Code (changed files with the Git panel's diff
viewer, a file list with Viewed ticks, threads and drafts under their lines),
Commits, Checks (logs, Rerun failed jobs where the host allows it) and Guide.
"Open beside thread" opens a linked thread with `?pr=URL`, which shows the same
review in its Git dock; the dock's PR view also has a Review button per linked PR.

- **Drafts.** Selected diff lines or a whole file become draft comments, stored
  on the Supervisor (table `pull_request_drafts`) per PR and per author, so a phone
  and a desktop see the same drafts. Agents have their own drafts and never see or
  send the owner's. The review summary is a draft too. Submit sends Comment,
  Approve or Request changes with every draft in one review; only what was sent is
  cleared. A draft written on an older head says so.
- **Head guard.** The page pins the head it loaded. A poll (every minute and when
  the page shows again) notices new commits and offers "Load new commits". Submit
  and merge carry that head and are refused when the host has moved on (GitHub,
  Forgejo and GitLab approval also guard in the write itself).
- **Viewed files.** A ticked file folds away. GitHub keeps the state itself
  (`markFileAsViewed`; its dismissed state shows as Changed). Other hosts keep it
  in `pull_request_viewed` with the file's blob id (else a digest of its diff): a
  push that changes the file shows it as Changed.
- **Merging.** Methods follow the repository. "Remove agent credits" (default in
  Settings → Source control) reads the host's default message (GitHub
  `viewerMergeBodyText`, GitLab default merge/squash messages, otherwise built
  from the commits), drops `Co-authored-by` lines whose e-mail belongs to a coding
  agent (`noreply@anthropic.com`, `codex@openai.com`, Copilot, Cursor and others)
  and "Generated with …" lines, keeps human co-authors and code blocks, and shows
  the result before merging. Rebase merges keep the original commits, so credits
  stay there. Auto-merge, ready for review, convert to draft, close, reopen and
  request reviewers follow the host; GitHub also opens revert PRs.
- **Diffs after a push.** Forgejo refreshes a PR's diff some
  time after a push. With a local checkout the Code tab and the guide fetch the
  head branch (from the fork for fork PRs) into `refs/pockymoe/review/…`, check it
  is the head the host reports, and diff locally; the refs are removed afterwards.

### Review guides

Guide → Write guide produces an ordered tour of the change: stops in reading
order with a summary, an optional "look closely" call (tradeoff, contract,
product, risk, accessibility), code excerpts, line notes and questions; mechanical
files are grouped at the end. The writer runs in a temporary shared clone of the
local repository at the PR head (no checkout in the user's working tree, files
read-only): Codex with `--sandbox read-only`, or Claude Code limited to Read, Grep,
Glob and `git diff/log/show`, 15 minutes at most; "Saved model connection" sends
the diff in the prompt instead. The answer is checked against the real diff
(excerpts clamped into one hunk and 25 lines, notes inside excerpts, every changed
file placed once, an "Other files" stop for the rest) and stored per PR in
`pull_request_guides`; a guide for an older head is marked and can be rewritten.
Selected excerpt lines become drafts or a question for an agent ("Ask agent"
sends to a linked thread's composer or starts a new thread with the question).
Settings → Source control → Pull request review holds the writer, model and the
guide instructions, with an override per workspace. A guide needs a workspace with
the repository on this device.

### Stacks

A stack is a chain of PRs where each one's base branch is the head branch of the
one below. GitHub keeps stacks itself (github.com): lists read GraphQL
`stack`/`stackEntry`, a PR reads `GET /repos/{o}/{r}/stacks?pull_request=N`, and
the stack keeps its merged layers. Elsewhere, and for GitHub PRs outside a host
stack, the stack is inferred from the open PRs of the repository: a PR whose
base is another open PR's head sits on it (two open PRs from the same branch
name give no parent). Once lower layers merge, the stack finds its real base
through merged PRs whose head is that branch (merged after the layer above was
opened) and shows them as merged layers.

List rows carry a layers chip with the position ("2/3"); the review shows the
stack from the base up under the PR's header, every layer one tap away (on a
phone the open layer keeps its title and is centred; the others show their number).

- **Merge stack** merges the PR and every open layer below it. On a GitHub stack
  this is one `PUT …/pulls/N/merge-async` with the target's head: GitHub merges the
  layers together, through the merge queue when the base requires one and under
  its branch rules; the Supervisor waits up to two minutes and reports merged,
  enqueued or pending. Inferred stacks merge bottom to top: each layer is
  retargeted to the stack's base, then merged with its own head guard (waiting out
  a host that is still checking mergeability). After a squash or rebase merge the
  layers above are restacked (below) so the next layer holds only its own
  commits; that needs a workspace with the repository, and merge commits do not.
  Every open layer in the range must still be at the head the reviewer loaded
  (`expectedHeads`), or nothing is merged. Stack merges keep agent credits.
- **Rebase stack** replays every open layer onto the stack's base, bottom to top,
  in a temporary shared clone of the local repository (the user's checkout and
  index are never touched). Each branch is checked against the head the reviewer
  loaded and pushed with `--force-with-lease` on it, using the device's Git
  credentials; a conflict stops at that layer and says how many were pushed.
  Layers whose base merged are retargeted. History is rewritten and checks start
  again, which the confirmation says.
- **Creating a stacked PR**: the thread PR form's "Stack on PR" or
  `pockymoe pr create --head BRANCH --stack-on N` uses PR N's head branch as the
  base. On GitHub the new PR also joins N's stack (`POST …/stacks/{n}/add`) or
  starts one with N (`POST …/stacks`); a refused join is reported, the PR stays.

| Host | Detect | Merge stack | Rebase stack | Create |
| --- | --- | --- | --- | --- |
| GitHub (github.com) | host stacks; inferred for other PRs | host stack in one call (merge queue, branch rules); inferred bottom to top | yes | base + join the host stack |
| GitHub Enterprise | inferred (no stack fields) | bottom to top | yes | base |
| GitLab | inferred (MR dependencies are a Premium feature and not used) | bottom to top, `target_branch` retarget, `sha` guard | yes | base |
| Forgejo / Gitea | inferred | bottom to top, `base` retarget, `head_commit_id` guard | yes | base |

Agents: `pockymoe pr review stack N`, `review merge-stack N --expected-heads 12:SHA,13:SHA
[--method squash]`, `review rebase-stack N --expected-heads …`, `pr create --stack-on N`.

### Hosts

| Host | Review | Line / file comments | Reply / resolve | Viewed | Rerun | Other |
| --- | --- | --- | --- | --- | --- | --- |
| GitHub | Comment, Approve, Request changes (one GraphQL review) | both, ranges | both | on GitHub | failed jobs of a run | revert PR, auto-merge |
| GitLab | Comment, Approve (`sha` guard), Request changes | both (range noted in the text) | both | device | pipeline retry | auto-merge |
| Forgejo / Gitea | Comment, Approve, Request changes (needs a summary) | lines; file comments go into the review text; ranges noted | reply as a one-comment review on the line; no resolve API | device | — | auto-merge |

### Agents

`pockymoe pr review show|files|comment|drafts|discard|submit|reply|resolve|viewed|reviewers|state|merge|rerun|revert|guide`
gives agents the same review state and actions on their own thread's repository
or a linked PR (`pockymoe guide pr`). Agent drafts are separate from the owner's.

### HTTP

Owner-only, like every `/api/source-control/` route:

- `GET /api/source-control/pull-requests?state=open|closed|merged|all` → `{pulls, repositories, viewers, fetchedAt}`
- `POST /api/source-control/pull-requests/{action}` with `url` and the action's fields:
  `detail`, `head`, `files`, `drafts`, `draftSave`, `draftDelete`, `submit`
  (`event`, `body`, `expectedHead`), `reply`, `resolve`, `comment`, `update`, `viewed`
  (`paths`, `viewed`, `revisions`), `reviewers` (`add`, `remove`), `state`
  (`close|reopen|draft|ready`), `merge` / `autoMerge` (`method`, `expectedHead`,
  `removeAgentCredits`), `mergeMessage`, `rerun` (`token`), `revert`, `guide`,
  `guideShow`, `link` (`threadId`), `workOn` (`workspaceId`), `stack`,
  `mergeStack` (`method`, `expectedHeads: [{number, headSha}]`), `rebaseStack` (`expectedHeads`).
- `GET/PUT /api/source-control/pull-request-views`
- Settings: `review` in `/api/source-control/settings` (`removeAgentCredits`,
  `guideSource`, `guideModel`, `guideInstructions`, `guideWorkspaceInstructions`).

## Git identity, keys and sign-in

Device-level git state, for any device (a sandbox shows it on its own page:
the Git section of its Sandbox tab, [sandboxes](sandboxes.md#web)).
Everything runs as the Supervisor's user in its HOME. `GH_TOKEN`,
`GITHUB_TOKEN`, `GH_ENTERPRISE_TOKEN`, `GITHUB_ENTERPRISE_TOKEN`, `GH_HOST` and
`GH_CONFIG_DIR` are removed from every `gh` and `git` run here and from the
GitHub CLI sign-in terminal, so they act on the account gh saved;
`githubCli.environment` names those the Supervisor has (other features, such as
`gh api` for host reads, may still use them).

- **Identity.** `PUT /api/source-control/identity {name?, email?}` runs
  `git config --global user.name|user.email`. An absent field is left alone, an
  empty one is unset; one line, no `<` or `>`.
- **GitHub CLI.** The sign-in terminal ([device setup](device-setup.md#signing-in-to-a-harness))
  takes `{agentId: "github-cli"}` and runs `gh auth login --web --git-protocol https`:
  the one-time code and URL appear in the terminal, and gh then becomes git's
  HTTPS credential helper. When it ends, the `github-cli` job is `signedIn` only
  if `gh auth status` shows a working account that was not there when the
  terminal opened, or gh rewrote its `hosts.yml` (a new login of the same
  account). An abandoned login is not a success, even if an earlier account
  still works; the job's message says so.
- **Pasted token.** `POST /api/source-control/github-token {token, hostname?}`
  (default `github.com`) pipes the token to `gh auth login --with-token
  --git-protocol https` on standard input, never as an argument, then runs
  `gh auth setup-git`. gh keeps it (keyring or its own file); Pockymoe does not
  store, log or return it, and a refusal's message is scrubbed of it. The token
  must travel only inside the encrypted device channel or on the device itself:
  - the Relay refuses a request to this route without the encrypted envelope
    (`x-rcd-key`, `x-rcd-request`, `x-rcd-enc`) before it reads the body, so it
    never buffers or forwards a plain token (`encryption_required`);
  - the device refuses a relayed request that is not encrypted, and a direct one
    that does not come from a loopback peer or carries `Forwarded`,
    `X-Forwarded-For` or `X-Real-IP` (a proxy). The Supervisor serves plain HTTP
    and has no TLS of its own, so loopback is the only direct channel accepted;
  - the Web sends this request only through the encrypted device channel, never
    as a plain relay or network request.

  Forgejo tokens still go into the host settings above.
- **SSH key.** `POST /api/source-control/ssh-key {comment?, replace?}` runs
  `ssh-keygen -t ed25519 -N ""` and puts the pair at `~/.ssh/id_ed25519`
  (`~/.ssh` is made `0700`). It returns only the public key, its fingerprint and
  comment; the private key never leaves the device. Requests run one at a time.
  The pair is generated in a staging directory beside it. Without `replace` it
  is hard-linked into place, which never overwrites: an existing key, or one that
  appears meanwhile, is refused with `ssh_key_exists`. With `replace` the old pair
  is moved aside until both new files are in place and is put back if a move
  fails; once the new pair is in place, the old one is kept as
  `~/.ssh/id_ed25519.pockymoe-old` and `id_ed25519.pub.pockymoe-old` (`0600`),
  replacing an older backup. Backups are not listed as keys and ssh does not
  use them. Staging directories (`.pockymoe-keygen-*`, `.pockymoe-import-*`)
  that a crash left in `~/.ssh` are removed at startup and before each
  generate or import: only real directories owned by the Supervisor's user,
  never through a symlink. The key has no passphrase, so agents can use it; add the public
  key to the host as a user or deploy key.
- **Imported SSH key.** `POST /api/source-control/ssh-key/import {privateKey,
  replace?}` installs an existing private key. It travels like the pasted token
  (below): only inside the encrypted device channel or on the device itself,
  the Relay refusing a plain request before it reads the body; the body may be
  at most 32 KiB and the key 16 KiB.
  - **Accepted.** One OpenSSH (`BEGIN OPENSSH PRIVATE KEY`) or PEM RSA or EC
    key without a passphrase: ed25519, ECDSA, or RSA of at least 2048 bits. A
    key with a passphrase is refused with `ssh_key_passphrase` (agents cannot
    type it; remove it with `ssh-keygen -p` or generate a dedicated key);
    anything else, including PKCS#8 and security-key (`sk-`) keys, with
    `invalid_input`.
  - **Checked aside.** The key is written to a `0600` file in a staging
    directory inside `~/.ssh` (made `0700`), and `ssh-keygen -y -P ""` derives
    its public half there. The staging directory is removed on every path.
  - **Installed** at the standard name for its type, `~/.ssh/id_ed25519`,
    `id_ecdsa` or `id_rsa`, with the derived `.pub`, exactly like a generated
    key: without `replace` a key of that name is refused with `ssh_key_exists`
    (`details.name` names the file); with `replace` the old pair is kept as
    `<name>.pockymoe-old` and `<name>.pub.pockymoe-old`, as for a generated
    key (above).
  - **Never echoed.** The answer is the public half (as for a generated key).
    Errors do not quote the key or ssh-keygen's output; the request body is not
    logged, and the device overwrites its copy of the key once it has used it.
  - The Web's **Import SSH key…** window (the device's setup panel) always
    sends without `replace` first; only after `ssh_key_exists` does it ask,
    naming the file the device named, and then send `replace`. It does not
    guess the type from the pasted text.
    A device whose Supervisor predates the route answers 404 or 405; the window
    then says to update the device to import keys.
- **State.** `GET /api/source-control/git-state` returns `identity`,
  `githubCli` (`installed`, `signInAgentId`, `environment`, accounts with host,
  login, active, state, git protocol and `tokenSource`: `keyring`, `file` or
  `environment`), `credentialHelpers` (URL scope without user information, and a
  kind such as `githubCli`, `store`, `cache` or `other`, never the helper's
  text), `savedTokens` (host and kind of saved host tokens), `sshKeys` (each
  `~/.ssh/*.pub`: type, comment, fingerprint, public key, `hasPrivateKey`) and
  `repositories`: each registered workspace and each git checkout directly under
  the workspace root, once per top level, with branch, upstream, ahead, behind,
  `dirty` (changed tracked files; untracked files are not scanned) and
  `lastCommitAt`.
  - **Bounds.** At most 100 repositories, eight probed at a time, four seconds
    each and fifteen in all; one that runs out of time is `readable: false`
    (`timedOut`), and one not reached sets `repositoriesTruncated`. `gh auth
    status`, which asks GitHub, gets eight seconds. One scan runs at a time and
    its answer is reused for ten seconds; a change through these routes clears it.
  - **Repository configuration.** Git runs with `core.fsmonitor=false`,
    `core.hooksPath=`, `diff.external=`, `core.untrackedCache=false` and no
    optional locks. A repository's own configuration can still name clean or
    smudge filters that `git status` may run; that is the same exposure as the
    thread Git routes, which read the same checkouts.
- **Admin summary.** `GitStateSummary` (`git_state_summary`) reduces that to
  `{identity, credentials: ["githubCli","ssh","credentialHelper","savedToken"], repositories}`:
  kinds and a count, no names, accounts, paths or branches. It is what an org
  admin may see of a sandbox. It is cheap enough to report every minute: it uses the
  last scan when that is under ten minutes old, otherwise only local reads (git
  config, `~/.ssh`, gh's `hosts.yml`, a count of candidate repositories), with
  no network call and no repository status.

These routes are owner-only like the rest of `/api/source-control/`: no share,
grant, project member or peer reaches them, a local agent's CLI token opens only
`/api/cli`, and a scoped agent interface is refused.

## Repository creation

Settings → Source control can clone a Git URL into the configured development
home. Clones run as background jobs; failures are visible. SSH failure falls back
to HTTPS. A private staging directory keeps partial clones out of the final path.
The PR panel can publish a repository with no remotes through GitHub, GitLab or
Forgejo: it creates a remote (private by default), adds origin and pushes. A push
failure leaves the created remote visible for recovery rather than deleting it.

## Worktree setup

A source checkout may contain `.pockymoe/worktree.json`:

```json
{
  "copyFiles": [".env"],
  "submodules": true,
  "sparsePatterns": ["/crates/", "/Cargo.toml"],
  "commands": ["cargo metadata --no-deps --format-version 1"]
}
```

Managed worktree creation copies files, applies sparse patterns, initializes
submodules and runs commands in order. Copy paths must stay inside the source and
destination checkouts; existing files are never overwritten. Commands have bounded
output and a two-minute deadline each. The creation response includes setup output
or the failure and retains the registered worktree for inspection. Setup output and errors are also
shown after the PR panel's Create worktree action. Repository setup commands are
executable project configuration; review them before creating a worktree.

`pockymoe pr cleanup` suggests managed worktrees merged into the default remote
branch, or created from a PR that is now closed/merged, when no other thread is
associated with them and no thread has their path configured. Removal still goes through the existing safe
`pockymoe worktree remove ID` checks; suggestions never delete files.

## HTTP surface

All routes below require the owner; local agents use the restricted CLI bridge.

- `GET/PUT /api/source-control/settings`, `POST /api/source-control/scan`
- `GET /api/source-control/git-state`, `PUT /api/source-control/identity`,
  `POST /api/source-control/ssh-key`, `POST /api/source-control/ssh-key/import`,
  `POST /api/source-control/github-token`

A recipient with their own profile has the same git-state routes for that
profile under `/api/profile/*` ([device profiles](device-profiles.md#profile-routes)),
with the same sealed-body rule for the token and the imported key.
- `POST /api/source-control/clone`, `GET /api/source-control/jobs/{id}`
- `GET/POST /api/threads/{id}/pull-requests` (links / create)
- `POST /api/threads/{id}/source-control/{action}` for PR/issue operations,
  link/unlink, scan, watch/unwatch/watchStatus, workOn, generate, publish, cleanup and removeWorktree.

PR/issue operations use `number`, optional `kind: "issue"`, and optional
`workingCopyId`. `list` accepts `state: "open" | "merged" | "closed" | "all"`
(default `"open"`) across GitHub (REST and search qualifiers), GitLab, and
Forgejo (filtering merged vs unmerged closed PRs on REST hosts). `url` selects an item already linked to this thread. Merge takes
`expectedHead` and `method: "merge" | "squash" | "rebase"`. Host response payloads
are under `data`; links and watch state use their own fields.
