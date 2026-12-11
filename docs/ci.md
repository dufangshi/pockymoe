# CI scope

Ordinary pull requests run `PR checks` (`.github/workflows/ci.yml`). Checks are
selected from the PR's changed paths, and a newer push cancels the older PR run.
The final merged SHA on `main` also produces the aggregate used by release and
deployment gates; direct pushes are rejected: `main` in this repository and in `dufangshi/pockymoe-app`
requires the stable aggregate through branch protection, including for admins, and
does not require branches to be up to date, because release gates check the final SHA.
The shared UI repository has no required check; `thread-ui.sha` is checked here.

| Changed area | Automatic checks |
| --- | --- |
| Rust, Cargo configuration, migrations | Linux formatting and `cargo check --workspace --locked` |
| Protocol crate, shared package, Cargo manifests/lockfile | Protocol wire tests and Rust/TS thread discriminant contract tests |
| Supervisor Web, shared/plugin packages, `thread-ui.sha`, `ci.yml`, `.github/actions/web-setup` | Three parallel jobs, each set up by `.github/actions/web-setup` (pinned shared UI, dependencies, shared UI build): Web typecheck; Vitest in four shards; production build, delivered status styles and the focused production Chromium check |
| Native bootstrap, legacy npm launcher or Node scripts | Native SH/legacy launcher, updater, and historical publishing-script unit tests; no product installation or release build |
| Treer integration packaging | Bundled setup freshness, shell syntax and offline Python installer/configuration tests |
| GitHub Actions workflows | actionlint; ShellCheck warnings/errors (not style or informational suggestions) |
| Documentation, agent instructions, browser-only E2E files, Windows Device Manager | No automatic product build; agents validate relevant changes locally |

Documentation-only and version-only changes retain the address guard, classifier
regressions and aggregate, without product builds.

Root Node manifests/lockfiles and TypeScript configuration select their affected
package checks. Web changes do not compile Rust. npm-only changes need neither
pnpm installation nor Web compilation.

Web Vitest gives a test 20 s and a Testing Library wait (`findBy*`, `waitFor`)
5 s: many suites drive whole panels through jsdom, and on a 4-vCPU runner with
four workers they take two to four times their idle time, so the defaults
(5 s and 1 s) failed tests that pass in a second idle. A passing wait returns
as soon as its condition holds. Wait on the state the test needs (a call made,
an element shown), never on a sleep, and do not raise these per test. In CI
(`CI` set) a failed test runs once more, as nextest does for Rust; one that
then passes is listed by `src/test/flakyReporter.ts` as a warning annotation
and in the job summary under "Flaky Web tests" and should be fixed. Local runs
do not retry.

Web Vitest keeps its default exclusions and excludes `apps/supervisor-web/e2e/`.
That directory contains Playwright suites; run them with an explicit config,
spec and browser project following the focused E2E skill. Unit files outside
`src/`, such as static-hosting regressions, remain part of Vitest discovery.

`PR checks complete` aggregates selected job results, including failures and
cancellations, and is the only main-repository check intended to be required.

A push to main whose merge commit has the same tree as the head of the pull
request that became it, and whose aggregate passed on that pull request, runs
no suites: `Select relevant checks` asks `scripts/required_aggregate.py
--covered-by-pull-request` and selects nothing, so the push aggregate passes in
about a minute. The pull request already checked these exact files; running
them again could only add a timing failure. Any other push (a branch that did
not contain main when it merged, a failed or unreachable query) runs its
selected suites as before.
Version-only diffs parse the allowed root package/workspace/owned lockfile
version fields; any dependency, removal or other field change selects its normal
tier. Unknown inputs select Rust, Web and script checks conservatively.
Shared UI validation consumes the exact full SHA in `thread-ui.sha` and verifies
it belongs to the published shared UI main history, matching deployment. Relevant local regression
tests remain part of implementing changes; passing compilation is not a substitute
for a test of a changed behavior.

The Web typecheck job checks the tracked shared UI `dist`. The build job builds
production Web with an audit-only HTML entry. Dependency installs and the browser
download are bounded and retried once, so a stalled download fails in minutes;
the Chromium headless shell is cached by Playwright version and installed without
system packages (the runner image already has them). `scripts/check-built-status.mjs`
requires the static running rings, lit badge and request-only animation rules in
both delivered bundles and rejects the removed status clock. A focused Chromium
Playwright check consumes the production fixture, without shared source CSS or a
Supervisor, and checks computed styles, reduced motion, and no animations or timer
activity with 30 running thread marks. It also mounts the real terminal, Mermaid
transcript from the built package, including cursor-blink control sequences
and standalone SVG. Third-party
keyframe definitions can remain in delivered assets; the check requires their
rendered consumers to stay static.

## Full validation: explicit request only

`Full compatibility (manual)` retains the previous compatibility workflow at
`.github/workflows/platform-compatibility.yml`. It accepts `workflow_dispatch` with `validation=full`, or an explicit `full-ci`
PR label through the PR aggregate. There is no schedule or automatic full run.
It runs every retained suite without
path filtering, even when invoked on a documentation-only commit:

- Rust workspace tests on Linux, macOS, and Windows; Linux formatting and Clippy.
- Windows Device Manager build, verification, and downloadable artifact.
- Web typecheck, tests, and production build.
- Rust release binary build and native bootstrap verification.

An agent may dispatch it or add `full-ci` only when the user explicitly asks for full validation.
Ordinary instructions to fix, test, commit, push, or merge do not request it.
Use a pushed ref, record the resulting run ID and `headSha`, and watch that run:

```bash
gh workflow run platform-compatibility.yml --ref <pushed-branch-or-tag>
gh run watch <run-id> --interval 30 --exit-status
```

For example, after the user requests a full check of main:

```bash
gh workflow run platform-compatibility.yml --ref main
```

The compatibility workflow does not publish packages, create a GitHub Release, or deploy
services. It does not include the separate browser E2E suite; select browser tests
using the focused-e2e skill, with a full browser run only upon explicit request.
The release and relay deployment workflows remain manual and keep their release
gates. Do not invoke a release dry-run as a routine check of a CI-only change.

`Web Pages Deploy` (`.github/workflows/pages-deploy.yml`) is the one automatic
deployment: a push to `main` that changes the Web, its packages, the setup scripts
or `thread-ui.sha` builds the static Web UI with the shared UI at that pinned SHA,
checks it with `scripts/check-static-web.mjs` and publishes it to GitHub Pages. It
can also be dispatched manually from `main`. `relay-deploy.yml` deploys only the
relay: dispatched by hand it builds the executable itself; as the relay step of a
runtime release it takes the Linux x64 executable that release already built.

The isolated chat-image pipeline has its own config and starts a real API-only
relay, static Web build and fake-harness Supervisor. Run it with assigned ports
and one browser project, after building the Rust binary and shared UI:

```sh
E2E_RELAY_PORT=19260 E2E_WEB_PORT=19261 E2E_EXPECT_DIAGNOSIS=1 \
  pnpm exec playwright test --config e2e/chat-image-pipeline.config.ts --project=desktop-chromium
```

`E2E_SUPERVISOR_BINARY` selects a legacy runtime; `E2E_ELECTRON_EXECUTABLE`
selects an independently packaged desktop client with an isolated profile.
`E2E_STATIC_WEB_DIST` optionally reuses a static build configured for that relay
port. The test sends a generated PNG through the real composer, activates a
worker update, checks native media without a controller, switches threads
without reloading, moves/restores the real
attachment to verify diagnosis and Retry, and damages the thumbnail cache to
verify original fallback. Image traces and video stay off for private local inputs;
visual captures refuse private inputs and remain in ignored `.scratch/`.

Runtime publication uses the manual `runtime-release.yml` workflow: `validation=auto` by default: tests for affected packages and their workspace
consumers, the native platforms and the published Web pin, complete asset assembly
and scanning, then immutable GitHub publication. A small `platforms` job builds the
native matrix: Linux x64 and ARM64 and Apple Silicon always, Windows x64 only with
`windows=true` (`ship.py release --windows`), which the owner asks for; without it
the Windows build, its worker smoke and its asset are skipped
([Windows builds](github-runtime.md#windows-builds)). The package job checks that the
artifacts match that plan and parses `setup.ps1` with PowerShell on Linux, since every
release carries it, and the published notes say whether the version has a Windows build. The diff is computed from the
latest trusted runtime release SHA to the final SHA, including changes before the
version bump. Database, migration, authentication and update paths select their
affected packages like every other change; none forces a workspace run.
The gate runs the selected tests with `cargo nextest run` (all test binaries in
one pool, `.config/nextest.toml`), builds them with line-table debug info only,
and optimizes the crypto crates in the dev profile, because unoptimized scrypt
made each account test take 20-65 s. nextest reports a test past 10 s as slow
and stops it at 60 s; keep timer-bound tests on short, injectable durations.
A failed test runs once more before the gate fails, and one that then passes
is listed as FLAKY in the summary and should be fixed.

The optional `Publish the sandbox image` job runs after publication and is
`continue-on-error` there: the release stands either way. Its builds fetch
packages from the pinned snapshot.ubuntu.com snapshot, which answered 503 for
minutes during the 0.14.37 and 2026-11-30 runs; apt retries each file and each
image build is tried once more after a minute. If it still fails, the job warns
and the image is published later with
`gh workflow run sandbox-image.yml -f version=X.Y.Z`.
The release profile builds without whole-program LTO and with four codegen
units for the two largest crates (`Cargo.toml` has the measurements); the
native build caches carry a `-profileN` key suffix that must be bumped whenever
that profile changes, because a fixed cache key is never saved again.
`validation=full` explicitly selects the full workspace. `channel=dry-run` builds
and verifies the complete artifacts without publishing, with or without Windows. The Windows worker smoke
compiles a tiny harness with rustc using the exact production launcher source;
it does not relink the full Supervisor test binary in release mode. Ancestor,
planned-platform, hash/version, bootstrap, address and immutability gates remain
mandatory. No npm publication job remains.

A release that changes relay code deploys the relay itself, before publishing.
`relay=auto` (the default) compares the release with the commit the relay runs,
which `scripts/relay-deployed.py` reads from the newest run whose `Deploy Rust
relay` job succeeded, and deploys when `crates/relay`, `crates/protocol`, the
relay proxy scripts or `relay-deploy.yml` changed, or when that commit cannot be
found or compared. `relay=deploy` and `relay=skip` force the choice. The relay
step waits for the test gate and the native builds, runs beside asset assembly,
and the publish job waits for it: a failed relay deployment publishes nothing.

`scripts/ship.py release` drives the whole release from a branch or from main:
preflight (no other release in flight, clean tree, shared UI pin on its main),
merge of main, next free version, notes from `changes/*.md`, pull request with
auto-merge, the gate, the dispatch, the run, and verification of the published
assets, checksum and version. It polls every few seconds and stops at the first
failed check, conflict or failed job. The version, `Cargo.lock`'s own package
versions and `docs/runtime-release-notes.md` are written only there; pull
requests describe their user-visible change in a `changes/<name>.md` fragment
([format](../changes/README.md)).

## Publication aggregates

Runtime publication and relay deployment require `PR checks complete` on the
exact final SHA from the trusted main push workflow. Client publication similarly
requires `Client checks complete` in the client repository. The latest run attempt
must have a successful aggregate; missing, failed or unqueryable results
block publication.

The aggregate of the pull request that was merged as that commit counts as
well, when the pull request came from this repository, targeted main, its head
has the same tree as the merge commit and its latest aggregate passed: its
checks already saw exactly these files. This holds when the branch contained
main when it merged, which `ship.py` arranges. It counts whatever main's push
run reports, pending or red: a second run of identical files differs only by
timing or runner, and the publish-time recheck must not fail a release that
the first gate passed because a later rerun was red. A SHA that neither a
passing main push aggregate nor such a pull request covers is blocked, so no
tree is published that no passing run checked. A separate non-required
quarantine failure is ignored by this gate. Branch protection is a repository setting and these workflows do not change it.

An emergency `allow_unchecked_ci` dispatch reason (client CLI:
`--allow-unchecked-ci REASON`) bypasses only this CI aggregate. The log records the
final SHA and a reason digest without printing incident text. All artifact,
signing/signature, address, ancestor and immutability gates remain mandatory.
The aggregate is rechecked before the write. Releases and relay deployments are
not cancelled in the middle of writes; newer PR checks still cancel old PR runs.

Before requiring the stable aggregate in branch protection, migrate documented
direct pushes to main (including shared UI pin updates) to PRs. The shared UI
repository has no workflow and must not be given a required check.

## Build reuse boundaries

Web PR, runtime Web and explicit full jobs cache the pnpm store using both the
root and published shared UI lockfiles. Client Windows jobs separately cache
public Electron and electron-builder downloads by OS, architecture and lockfile;
PR merge-ref caches do not become trusted main release artifacts. Cargo caches
are keyed on the pinned `RUST_VERSION`, not on the toolchains the runner image
happens to carry, so an image update does not force a full rebuild (it turned a
10-minute Windows release build into 17). No signing key, account profile, injected fixture package
or signed release artifact is cached or promoted across trust boundaries.

Pages skips deployments for proven version-field-only pushes. Its earlier-asset
carry uses at most six fetches at once, deduplicates dependencies and preserves
newest-first byte/age limits; logs omit the deployment origin. Publication/deploy
write jobs are not cancelled mid-write. Build artifact promotion across jobs or
from local validation to publication is deferred until provenance and final-byte
identity can be verified, rather than silently trusting a PR artifact.
