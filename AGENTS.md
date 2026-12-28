# Agent notes

Pockymoe is a self-hosted control plane for coding agents. The Supervisor, relay
and CLI are Rust under `crates/`; the Web UI is `apps/supervisor-web`. The shared
thread UI comes from the separate `dufangshi/pockymoe-thread-ui-rust` repository,
checked out at `pockymoe-thread-ui/`. Documentation index: [docs/README.md](docs/README.md).

## Code

- Keep runtime and HTTP in Rust under `crates/`; do not add a Node or TypeScript supervisor.
- ACP is the harness path. Put command or capability differences in a thin adapter under `crates/runtime/src/acp/` (`catalog.rs`, `capabilities.rs`).
- JSON field names are camelCase.
- Some `remote-codex`, `REMOTE_CODEX_` and `remoteCodex` identifiers must keep their old names. Read [docs/rename-pockymoe.md](docs/rename-pockymoe.md) before renaming one.
- Do not copy Android, iOS or Windows app sources into this tree.

## UI

- Every change to the Web, the shared UI or a theme pack follows [docs/ui-principles.md](docs/ui-principles.md). Read it before designing a control, menu, window, status mark, input or wording.
- Reuse the shared building blocks it names instead of making variants: `CopyButton`/`PathChip` for copying and paths, `StatusMark` for thread status, `useMenuKeyboard` for menus, `useModalFocus` for windows, `confirmAsync`/`ConfirmDialog` instead of `window.confirm`, `MiddleName` for truncated file names.
- An exception needs a reason in a code comment and in that document, in the same commit.
- Studio (default) and Terminal are the only maintained themes; packs in `themes/archive/` are frozen, so do not update or check them.
- Theme packs change appearance only, never behavior or meaning ([docs/theme-packs.md](docs/theme-packs.md)).
- Before finishing a UI change, look at it in both themes (Studio, Terminal), light and dark, at a phone and a desktop width.

## Checks and commits

- Run checks in proportion to the change: the affected crates or test names, formatting and compilation. Do not run `cargo test --workspace`, full browser suites, platform matrices or release dry-runs unless the user asks. See [docs/ci.md](docs/ci.md).
- For Web E2E, follow the [focused-e2e skill](.agents/skills/focused-e2e/SKILL.md): chosen specs and one explicit browser project.
- After a change passes its checks, commit the relevant files in each affected repository. Keep unrelated work out of the commit.

## Releases and deployment

Ship only what changed, and only through the channel that carries it:

| What changed | How it reaches users | Runtime release? |
| --- | --- | --- |
| Web or shared UI only (`apps/supervisor-web`, `pockymoe-thread-ui`, `themes/`) | `pages-deploy.yml` on merge to `main` | **No** |
| Supervisor / device code (`crates/` except relay-only code, `config/`, `skills/`, `scripts/setup.*`, `Cargo.*`) | runtime release, then each device updates | Yes |
| Relay code (`crates/relay`, `crates/protocol`) | the runtime release deploys the relay itself; a relay-only change dispatches `relay-deploy.yml` | Only if device code changed too |
| Windows Device Manager | its own release (`--latest=false`) | No |

Never cut a runtime release for a Web-only change, and never release "to be safe": a release
whose diff has no device-side change gives devices nothing and costs every owner an update.
`scripts/ship.py release` refuses such a release unless the owner asked for one (`--force`).

- Follow the [release-runtime skill](.agents/skills/release-runtime/SKILL.md) for runtime releases and installed-version problems. GitHub Releases are authoritative. A release is immutable; do not publish npm packages.
- A runtime release builds Windows only when the owner explicitly asks for it (`ship.py release --windows`), or when `ship.py` requires it for the transition. Otherwise it has no Windows asset and Windows devices stay on the newest release that has one ([Windows builds](docs/github-runtime.md#windows-builds)).
- The Windows Device Manager is released independently. Bump or release it only when its own UI, installer, tray/startup or self-update behavior changes, never for a runtime fix, and mark its releases `--latest=false`.
- The public Web UI is a GitHub Pages site that `pages-deploy.yml` builds on pushes to `main` with the shared UI at the SHA in `thread-ui.sha`; the relay is API-only.
- After a Web or shared UI change, push the shared UI and update `thread-ui.sha` on `main`. A runtime release deploys the relay itself when relay code changed; dispatch `relay-deploy.yml` from `main` only for a relay change that ships without a release.
- Do not edit the version or `docs/runtime-release-notes.md` in a pull request. Describe a user-visible change in `changes/<name>.md` ([format](changes/README.md)); `python3 scripts/ship.py release` writes the version and the notes when it cuts the release.
- Update a running Supervisor through its management Check/Update API (Settings), not by replacing its executable or killing it.

## Documentation and notes

- Skills live in `.agents/skills/` (Codex reads them there) and are linked as `.claude/skills` for Claude Code; add a skill once, under `.agents/skills/`.
- `docs/` holds only maintained documentation. Follow the rules in [docs/README.md](docs/README.md), and update docs in the same commit as the behavior they describe.
- Write plans, task notes, investigation logs and test evidence in `.scratch/`, which git ignores, never in `docs/`.
