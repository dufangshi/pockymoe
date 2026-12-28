# Documentation

Maintained documentation for Pockymoe. For the product overview, start with the
[README](../README.md).

## Index

**Setup**

- [Self-hosting a relay](self-host-relay.md) ([简体中文](self-host-relay.zh-CN.md))
- [Local mode](local-mode.md): one computer and its network, without a relay
- [Device setup, harnesses and upstreams](device-setup.md)
- [Shared upstream connections](upstream-connections.md): save, apply, and encrypted device synchronization
- [Native installation and GitHub runtime releases](github-runtime.md): install, update, and cleanup of old releases
- [Treer integration](treer-integration.md): hub, attach, pinned installation and launch profiles

**Development**

- [Windows Device Manager](windows-device-manager.md) — native Windows installation, themes, migration and independent releases.
- [Development](development.md): layout, running locally, tests, the update API
- [Architecture](architecture.md) and [code structure](code-structure.md)
- [CI scope](ci.md)
- [Web i18n](i18n.md)
- [Theme presets](theme-presets.md) and [theme packs](theme-packs.md)
- [UI and interaction principles](ui-principles.md): one pattern per action, copy, menus, secondary windows, expansion, status marks, alignment, touch sizes, input layout, wording; binding for every UI change
- [Web live updates and request budget](web-live-updates.md)
- [Rename: Remote Codex → Pockymoe](rename-pockymoe.md): identifiers that must keep their old names

**Operations and reliability**

- [Supervisor updates and interrupted-task recovery](supervisor-update-recovery.md)
- [Execution state, delivery and Supervisor ownership](execution-reliability.md)
- [Auth and connectivity modes](auth-and-connectivity-modes.md)
- [Relay account security and encrypted transport](relay-security-operations.zh.md)
- [Relay admin console](relay-admin.md): sections, server health and thresholds, admin actions, recorded statistics, retention and privacy, reads at scale, the read pool and cached authorization, the admin API
- [Account key trust](account-key-trust.md): device binding, strict mode, signed sharing, static Web hosting, migration
- [Personal profiles on a shared device](device-profiles.md): a recipient's own sign-ins and keys, thread pinning, who may drive, disabled profiles, the owner's list and delete, and the Web (share option, My setup, Personal setups, thread chip)
- [Orgs and projects](orgs-and-projects.md): signed admin roster chain, attachments, memberships, revocations, channels and project access; project messaging between people's threads; the relay's orgs, invitations and projects; how a bound device verifies and enforces them; the Web's org pages, invitations and admin signing
- [Device web previews through the relay](port-previews.md)

**Features and interfaces**

- [Guided tour](guided-tour.md): chapters, and the in-page sample device every account tours on
- [Thread interaction CLI](thread-interaction.md) and [cross-device peers](cross-device-peer.zh.md)
- [Source control hosts, pull requests and issues](source-control.md)
- [Git](git.md): the Git panel, rewind, diffs and Git writes
- [VS Code through Remote Tunnels](vscode.md): the owner's official VS Code on vscode.dev, install, sign-in, running, privacy
- [Worktree management](worktrees.md): thread working copies, actual cwd and controlled execution
- [Workspaces](workspaces.md): when a workspace was added and last opened (what counts as opening), and the shared list order
- [Agent isolation](agent-isolation.md): keep agents outside a device or workspace out of it
- [Dokploy connections and persistent sandboxes](environments.md): standalone sandboxes, sudo/locked/TUN profiles, host sign-in and directory mounts, joining an account (yours or a friend's)
- [Org sandboxes](sandboxes.md): org-owned devices assigned to one member; provisioner delegations, sandbox records, hand-offs and revocations; the provisioner's Dokploy provider, compose shape, volumes, reassignment and enrolment escrow; the sandbox image and its `container-run` keeper (not available in the product yet)
- [Thread event and item schema](thread-event-schema.md)
- [Thread text summary API](thread-summary.md): compact chronological public prose and context filters
- [Built-in feature plugins](builtin-plugins.md), [installed plugins](external-plugins.md), [content quality](content-quality.md), [VS Code](vscode.md) and [Plane](plane.md): Plane work items to threads by rules, through the Plane API or the bridge feed
- [Outside agents over MCP](mcp-outside-agents.md): stdio, HTTP OAuth, grants and call records
- [Device MCP servers](mcp-servers.md)
- [Automations and hooks](unified-hooks.md) and [watch summaries](watch-statistics.md)
- [Conversation search](global-search.md)
- [Desktop Web host](desktop-host.md): optional native services, verified client-update controls and draft lifetime
- [Mobile Web host](mobile-host.md): phone bridge, system-browser sign-in and activity surfaces
- [Thread notifications](thread-notifications.md)
- [Device monitoring](device-monitor.md) and [device turn statistics](device-statistics.md)
- [Model prices and subscription usage](model-pricing-and-subscription-usage.md) and [token speed](turn-token-speed.md)
- [Native subagents](native-subagents.md)
- [Chat diagrams](mermaid-diagrams.md)
- [Message shortcuts](account-composer-shortcuts.md)
- [The prompt editor and keyboards](prompt-editor.md): what may touch the prompt while a keyboard edits it, and how to record a keyboard's events
- [ACP slash commands, forks and Grok usage](acp-slash-fork-and-usage.md)
- [Side chats](side-chats.md): a fork beside a thread to ask about it, from a selection or the thread bar; saved and listed under the thread
- [Quick ask](quick-ask.md): "Ask aside", a `/btw`-style side question answered once from a thread's context without adding to it; per-harness method and prompt-cache measurements

**Harnesses**

- [Switching harnesses](harness-switching.md): portable history, saved sessions, CLI and API
- [Native harness protocols](native-harnesses.md): ACP and direct harness connections
- [Harness lifecycle](harness-lifecycle.md): when harness processes load and are released, limits, memory
- [Context inspection](context-inspection.md): optional Codex and Claude context categories, precision and APIs
- [Automatic approval](auto-approval.md): the four permission modes, which agents review approvals themselves, refusals and missing verdicts
- [Model and reasoning effort](model-settings.md): effort levels per model, changes during a turn, the models a turn shows
- [Prompt attachments](prompt-attachments.md): the 1 GiB limit, chunked uploads, where the bytes are and when they are cleaned up
- [Storage](storage.md): disk use of the Supervisor database, history cleanup (command output, command text, diffs) and reclaiming space
- [Managed ACP adapters](managed-acp-adapters.md): installs, and cleanup of old installations
- [DeepSeek Harness bridge](dsh-adapter.md)
- Claude: [background waits and wakes](claude-background-wake.md), [scheduled-turn history](claude-scheduled-history.md)

**Release input**

- [runtime-release-notes.md](runtime-release-notes.md) is the body of the next
  GitHub runtime release (`runtime-release.yml` reads it). Replace it for each
  release; published notes live on GitHub Releases.

## Rules for this directory

These rules apply Anthropic's guidance for agent instruction files: keep
always-loaded instructions short, link to docs instead of copying them, and
prune what is stale ([best practices](https://code.claude.com/docs/en/best-practices),
[CLAUDE.md and AGENTS.md](https://code.claude.com/docs/en/memory)).

**What belongs here.** Documents that stay true for the current code and that a
new contributor or coding agent needs:

- how to set up, operate, release and recover the system;
- architecture, conventions and compatibility constraints;
- behavior and contracts of features, APIs and the CLI;
- how to test a component when that is not obvious.

**What does not belong here.** Put it in [`.scratch/`](../.scratch/README.md),
which git ignores, or leave it out of the repository:

- plans, proposals, design discussions and task lists;
- progress notes, verification or test-run records, audits and screenshots
  taken while working;
- incident timelines and operations logs;
- per-version release notes (GitHub Releases holds them);
- personal paths, host-specific details that only matter once, and secrets.

When a plan ships or an incident is resolved, write the lasting outcome into the
document for that component, in the present tense, and delete the rest.

**Writing and maintaining.**

- Describe current behavior for a reader who does not know the history. Leave
  out branch names, "this round" and "not yet released".
- One topic per file, with a kebab-case name and no dates, versions or words
  like "plan" or "preview". Write in English; a user-facing guide may have a
  `.zh-CN.md` translation.
- Update or delete a document in the same commit as the change that affects it.
  When renaming or removing one, search the repository for references to it;
  code comments and skills link to some documents.
- Add every new document to the index above. Keep images under
  `docs/assets/<topic>/`, and only those a document uses.

**Agent instructions.** `AGENTS.md` (also loaded as `CLAUDE.md`) holds only
rules that every session needs, ideally well under 200 lines. Multi-step
procedures belong in skills under `.agents/skills/`, and detail belongs in a
document linked from `AGENTS.md`. For each line, ask whether removing it would
cause mistakes; if not, remove it.
