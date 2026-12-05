#!/usr/bin/env python3
"""Ship a runtime release in one command, waiting on events instead of timers.

    python3 scripts/ship.py check                 # preflight only, changes nothing
    python3 scripts/ship.py release               # bump, PR, merge, release, verify
    python3 scripts/ship.py release --windows     # the same, with a Windows build

`release` runs on the branch that holds the work (its pull request becomes the
release) or on main (it makes a small `release/X.Y.Z` pull request). It:

1. refuses to start while another release is in flight or the tree is dirty;
2. merges origin/main, picks the next free version, writes it to
   package.json, Cargo.toml and Cargo.lock, and builds
   docs/runtime-release-notes.md from the fragments in changes/;
3. pushes, opens the pull request if needed and turns on auto-merge;
4. waits for the merge, stopping at the first failed check or a conflict;
5. waits until the publication gate accepts the merge commit, dispatches the
   runtime release (which deploys the relay first when relay code changed)
   and follows it to the end;
6. verifies the published assets, checksum and version.

A release builds Windows only with `--windows`, which the owner asks for: the
Windows build is slow and few devices run it. Without it the release has no
Windows asset and Windows devices keep the newest release that has one.

Every wait polls GitHub every few seconds and ends as soon as the state is
decided, so a failure is reported when it happens. Run it in the background
and read its last lines; the exit status is 0 only for a verified release.

The version and the notes are written here, at ship time, and nowhere else: a
feature branch never edits them, so two branches cannot collide on them.
"""
import argparse
import hashlib
import json
import os
import platform
import re
import subprocess
import sys
import tempfile
import time
from pathlib import Path

REPOSITORY = "dufangshi/pockymoe"
UI_REPOSITORY = "dufangshi/pockymoe-thread-ui-rust"
ROOT = Path(__file__).resolve().parent.parent
NOTES = ROOT / "docs" / "runtime-release-notes.md"
CHANGES = ROOT / "changes"
SECTIONS = ("New", "Changed", "Fixed", "Known limits")
CLOSING = "Update a device from Settings → Check/Update."
ASSETS = {
    "remote-codex-darwin-arm64", "remote-codex-linux-arm64-gnu", "remote-codex-linux-x64-gnu",
    "remote-codex-web.zip", "runtime-version.txt", "setup.sh", "setup.ps1", "SHA256SUMS",
}
WINDOWS_ASSET = "remote-codex-win32-x64-msvc-cli.exe"
# A device updates with the updater of the version it runs. Up to 0.14.27 that
# updater refused a release without every platform's build, so a release may
# skip Windows only once the published latest is this version or newer; the
# release of this version itself must include Windows.
FIRST_WINDOWS_OPTIONAL = "0.14.28"
LOCAL_ASSET = {("Linux", "x86_64"): "remote-codex-linux-x64-gnu", ("Linux", "aarch64"): "remote-codex-linux-arm64-gnu",
               ("Darwin", "arm64"): "remote-codex-darwin-arm64"}
POLL_SECONDS = 8


class Stop(Exception):
    """A condition the person running the release has to resolve."""


def say(text):
    print(f"[{time.strftime('%H:%M:%S')}] {text}", flush=True)


def run(*command, check=True, cwd=ROOT):
    result = subprocess.run(command, cwd=cwd, text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    if check and result.returncode != 0:
        raise Stop(f"`{' '.join(command)}` failed: {result.stderr.strip() or result.stdout.strip()}")
    return result


def git(*args, check=True):
    return run("git", *args, check=check).stdout.strip()


def gh_json(*args):
    return json.loads(run("gh", *args).stdout or "null")


# --- version and notes: pure functions, tested in ship.test.py -----------------

def version_key(version):
    return tuple(int(part) for part in version.split("."))


def next_version(latest, requested=None):
    """The patch after the latest published release, or the requested version if newer."""
    current = version_key(latest)
    if requested is None:
        return f"{current[0]}.{current[1]}.{current[2] + 1}"
    if not re.fullmatch(r"\d+\.\d+\.\d+", requested):
        raise Stop(f"{requested} is not a MAJOR.MINOR.PATCH version")
    if version_key(requested) <= current:
        raise Stop(f"{requested} is not newer than the published {latest}")
    return requested


def build_windows(latest, requested):
    """Whether the next release builds Windows: when asked, and while devices
    on the published `latest` would refuse a release without it."""
    if requested:
        return True
    if version_key(latest) < version_key(FIRST_WINDOWS_OPTIONAL):
        raise Stop(f"devices on {latest} refuse a release without a Windows build (their updater wants every "
                   f"platform), so this release must include Windows: run again with --windows. Releases after "
                   f"{FIRST_WINDOWS_OPTIONAL} may skip it.")
    return False


def expected_assets(windows):
    return ASSETS | {WINDOWS_ASSET} if windows else set(ASSETS)


def platforms_text(windows):
    return "Linux x64/ARM64, macOS and Windows x64" if windows else "Linux x64/ARM64 and macOS, without Windows"


def with_version(name, text, version):
    """`text` of package.json, Cargo.toml or Cargo.lock carrying `version`."""
    if name == "package.json":
        data = json.loads(text)
        data["version"] = version
        return json.dumps(data, indent=2, ensure_ascii=False) + "\n"
    if name == "Cargo.toml":
        updated, count = re.subn(r'(\[workspace\.package\][\s\S]*?\nversion\s*=\s*)"[^"]+"', rf'\g<1>"{version}"', text, count=1)
    else:
        # Only this workspace's own packages; a dependency keeps its version.
        updated, count = re.subn(r'(\[\[package\]\]\nname = "pockymoe(?:-[a-z0-9-]+)?"\nversion = )"[^"]+"', rf'\g<1>"{version}"', text)
    if not count:
        raise Stop(f"no version field found in {name}")
    return updated


def parse_fragment(text):
    """({section: [entries]}, summary) from one changes/*.md file.

    A line `Section: text` starts an entry; lines that follow belong to it.
    `Summary:` is the one-sentence headline candidate.
    """
    entries, summary, current = {name: [] for name in SECTIONS}, None, None
    for raw in text.splitlines():
        line = raw.rstrip()
        head = re.match(r"(Summary|New|Changed|Fixed|Known limits):\s*(.*)", line)
        if head:
            if head[1] == "Summary":
                summary, current = head[2].strip(), None
            else:
                entries[head[1]].append(head[2].strip())
                current = entries[head[1]]
        elif line.strip() and not line.startswith("#"):
            if current is None:
                raise Stop(f"a changes fragment has text outside an entry: {line.strip()!r}")
            current[-1] += " " + line.strip()
    if any(not entry for values in entries.values() for entry in values):
        raise Stop("a changes fragment has an empty entry")
    return entries, summary


def assemble_notes(fragments, summary=None):
    """Release notes from fragment texts (in file-name order)."""
    merged, headlines = {name: [] for name in SECTIONS}, []
    for text in fragments:
        entries, headline = parse_fragment(text)
        for name in SECTIONS:
            merged[name] += entries[name]
        if headline:
            headlines.append(headline.rstrip("."))
    if not any(merged.values()):
        raise Stop("the changes fragments contain no New, Changed, Fixed or Known limits entry")
    headline = summary or ("; ".join(headlines) + "." if headlines else None)
    if not headline:
        raise Stop("no headline: add a `Summary:` line to a fragment or pass --summary")
    parts = [headline.strip(), ""]
    for name in SECTIONS:
        if merged[name]:
            parts += [f"**{name}**", ""] + [f"- {entry}" for entry in merged[name]] + [""]
    return "\n".join(parts + [CLOSING, ""])


# What a runtime release carries to devices. A change only outside these paths
# (the Web, the shared UI pin, docs, CI) reaches users without a release.
DEVICE_PATHS = ("crates/", "config/", "skills/", "scripts/setup.sh", "scripts/setup.ps1",
                "Cargo.toml", "Cargo.lock", "npm/")
RELAY_ONLY_PATHS = ("crates/relay/",)


def device_changes(paths):
    """Changed paths a runtime release would deliver to devices (relay-only code excluded)."""
    return sorted(p for p in paths if p and any(p == d or p.startswith(d) for d in DEVICE_PATHS)
                  and not any(p.startswith(r) for r in RELAY_ONLY_PATHS))


def only_version_lines(diff):
    """True when a unified diff changes nothing but `version = "…"` lines."""
    changed = [line[1:].strip() for line in diff.splitlines()
               if line[:1] in "+-" and not line.startswith(("+++", "---"))]
    return bool(changed) and all(re.fullmatch(r'version = "[^"]+"', line) for line in changed)


def failed_checks(rollup):
    """Names of checks that finished without passing."""
    bad = {"FAILURE", "TIMED_OUT", "CANCELLED", "ACTION_REQUIRED", "STARTUP_FAILURE", "ERROR"}
    return sorted({item.get("name") or item.get("context") or "?" for item in rollup or []
                   if (item.get("conclusion") or item.get("state") or "") in bad})


# --- GitHub state ---------------------------------------------------------------

def latest_release():
    tags = gh_json("release", "list", "-R", REPOSITORY, "--limit", "30", "--exclude-drafts", "--exclude-pre-releases", "--json", "tagName")
    versions = [t["tagName"][1:] for t in tags if re.fullmatch(r"v\d+\.\d+\.\d+", t["tagName"])]
    if not versions:
        raise Stop("no published runtime release found")
    return max(versions, key=version_key)


def releases_in_flight(own_pr=None):
    """Other people's release work: running release workflows and open release pull requests."""
    found = []
    for status in ("queued", "in_progress"):
        for item in gh_json("run", "list", "-R", REPOSITORY, "--workflow", "runtime-release.yml", "--status", status, "--json", "databaseId,headSha"):
            # A run that already published only has its optional follow-up left.
            jobs = gh_json("run", "view", str(item["databaseId"]), "-R", REPOSITORY, "--json", "jobs")["jobs"]
            if not any(j["name"].startswith("Publish immutable") and j.get("conclusion") == "success" for j in jobs):
                found.append(f"runtime release run {item['databaseId']} is {status}")
    for pull in gh_json("pr", "list", "-R", REPOSITORY, "--state", "open", "--json", "number,title,headRefName"):
        if pull["number"] != own_pr and (pull["headRefName"].startswith("release/") or re.match(r"Release \d+\.\d+\.\d+", pull["title"])):
            found.append(f"pull request #{pull['number']} ({pull['title']}) is an open release")
    return found


def preflight(own_pr=None):
    run("gh", "auth", "status")
    if git("status", "--porcelain", "--untracked-files=no"):
        raise Stop("the working tree has uncommitted changes; commit or stash them first")
    blocking = releases_in_flight(own_pr)
    if blocking:
        raise Stop("another release is in flight: " + "; ".join(blocking) + ". Wait for it, then run again.")
    latest = latest_release()
    ui = (ROOT / "thread-ui.sha").read_text().strip()
    require_published_ui(ui)
    return latest, ui


def require_published_ui(ui):
    compare = gh_json("api", f"repos/{UI_REPOSITORY}/compare/{ui}...main")
    if compare.get("status") not in ("identical", "ahead"):
        raise Stop(f"thread-ui.sha {ui[:8]} is not on the shared UI's main; push the shared UI first")


def released_ui(sha):
    """The shared UI pinned by the commit being released. Merging main (here or
    when the PR merges) can bring a newer pin than the one read at the start."""
    git("fetch", "-q", "origin", sha)
    ui = git("show", f"{sha}:thread-ui.sha").strip()
    if not re.fullmatch(r"[0-9a-f]{40}", ui):
        raise Stop(f"thread-ui.sha at {sha[:8]} is not a full commit SHA")
    require_published_ui(ui)
    return ui


def open_pull_request(branch):
    pulls = gh_json("pr", "list", "-R", REPOSITORY, "--head", branch, "--state", "open", "--json", "number")
    return pulls[0]["number"] if pulls else None


# --- steps ----------------------------------------------------------------------

def prepare(version, summary):
    """Write the version and the notes into the working tree; returns changed paths."""
    paths = []
    for name in ("package.json", "Cargo.toml", "Cargo.lock"):
        path = ROOT / name
        path.write_text(with_version(name, path.read_text(), version))
        paths.append(name)
    fragments = sorted(p for p in CHANGES.glob("*.md") if p.name != "README.md") if CHANGES.is_dir() else []
    if fragments:
        NOTES.write_text(assemble_notes([p.read_text() for p in fragments], summary))
        for path in fragments:
            git("rm", "-q", "--", str(path.relative_to(ROOT)))
        paths.append(str(NOTES.relative_to(ROOT)))
    else:
        # Notes written by hand for this release are accepted; stale ones are not.
        last = f"v{latest_release()}"
        git("fetch", "--force", "-q", "origin", f"refs/tags/{last}:refs/tags/{last}")
        if not git("diff", "--name-only", last, "--", str(NOTES.relative_to(ROOT))):
            raise Stop("no changes/*.md fragment and docs/runtime-release-notes.md still describes the last release; add a fragment")
    return paths


def wait_for_merge(number):
    say(f"waiting for pull request #{number} to merge")
    seen = None
    while True:
        pull = gh_json("pr", "view", str(number), "-R", REPOSITORY, "--json", "state,mergeStateStatus,mergeCommit,statusCheckRollup")
        if pull["state"] == "MERGED":
            return pull["mergeCommit"]["oid"]
        if pull["state"] == "CLOSED":
            raise Stop(f"pull request #{number} was closed without merging")
        failed = failed_checks(pull.get("statusCheckRollup"))
        if failed:
            raise Stop(f"pull request #{number} has failed checks: {', '.join(failed)}. Read them with `gh pr checks {number}`, fix, push, and run again.")
        if pull["mergeStateStatus"] == "DIRTY":
            raise Stop(f"pull request #{number} conflicts with main (main moved). Run again: it merges main first.")
        if pull["mergeStateStatus"] != seen:
            seen = pull["mergeStateStatus"]
            say(f"  merge state: {seen.lower()}")
        time.sleep(POLL_SECONDS)


def wait_for_gate(sha):
    say("waiting for the publication gate")
    while True:
        gate = run(sys.executable, "scripts/required_aggregate.py", "--repository", REPOSITORY, "--sha", sha, check=False)
        if gate.returncode == 0:
            say("  " + gate.stdout.strip().splitlines()[-1])
            return
        runs = gh_json("run", "list", "-R", REPOSITORY, "--workflow", "ci.yml", "--commit", sha, "--event", "push", "--json", "status,conclusion,databaseId")
        if runs and all(r["status"] == "completed" and r["conclusion"] != "success" for r in runs):
            raise Stop(f"PR checks failed on main for {sha[:8]} (run {runs[0]['databaseId']}); nothing was released")
        time.sleep(POLL_SECONDS)


def require_tolerant_updater():
    """Stop unless FIRST_WINDOWS_OPTIONAL was really released with the updater
    that accepts a release without Windows (another release may have taken
    that version first)."""
    tag = f"v{FIRST_WINDOWS_OPTIONAL}"
    run("git", "fetch", "--force", "-q", "origin", f"refs/tags/{tag}:refs/tags/{tag}", check=False)
    shipped = run("git", "show", f"{tag}:scripts/ship.py", check=False).stdout
    if f'FIRST_WINDOWS_OPTIONAL = "{FIRST_WINDOWS_OPTIONAL}"' not in shipped:
        raise Stop(f"{tag} was released without the updater that accepts a release without Windows. Set "
                   "FIRST_WINDOWS_OPTIONAL in scripts/ship.py to the first release that has it, and include "
                   "Windows until then: run again with --windows.")


def dispatch_release(sha, ui, relay, windows):
    before = {r["databaseId"] for r in gh_json("run", "list", "-R", REPOSITORY, "--workflow", "runtime-release.yml", "--limit", "20", "--json", "databaseId")}
    run("gh", "workflow", "run", "runtime-release.yml", "-R", REPOSITORY, "--ref", "main",
        "-f", "channel=latest", "-f", "validation=auto", "-f", f"relay={relay}", "-f", f"thread_ui_sha={ui}",
        "-f", f"windows={'true' if windows else 'false'}")
    for _ in range(40):
        time.sleep(3)
        for item in gh_json("run", "list", "-R", REPOSITORY, "--workflow", "runtime-release.yml", "--limit", "20", "--json", "databaseId,headSha"):
            if item["databaseId"] not in before:
                if item["headSha"] != sha:
                    raise Stop(f"the release run {item['databaseId']} started on {item['headSha'][:8]}, not the merged {sha[:8]}: main moved. Cancel it and run again.")
                return item["databaseId"]
    raise Stop("the release workflow was dispatched but no run appeared")


def follow_run(run_id):
    say(f"following release run {run_id}")
    reported = {}
    while True:
        view = gh_json("run", "view", str(run_id), "-R", REPOSITORY, "--json", "status,conclusion,jobs")
        for job in view["jobs"]:
            state = job.get("conclusion") or job["status"]
            if reported.get(job["name"]) != state and state not in ("queued", "waiting", "pending"):
                reported[job["name"]] = state
                say(f"  {job['name']}: {state}")
        failed = [j["name"] for j in view["jobs"] if j.get("conclusion") in ("failure", "cancelled", "timed_out")
                  and "(optional)" not in j["name"]]
        if failed:
            raise Stop(f"release run {run_id} failed in: {', '.join(failed)}. Read it with `gh run view {run_id} --log-failed`; do not rerun blindly.")
        # The optional sandbox image job may still run after the release exists.
        if any(j["name"].startswith("Publish immutable") and j.get("conclusion") == "success" for j in view["jobs"]):
            return
        if view["status"] == "completed":
            raise Stop(f"release run {run_id} ended ({view['conclusion']}) without publishing")
        time.sleep(POLL_SECONDS)


def verify_release(version, sha, windows):
    tag = f"v{version}"
    release = gh_json("release", "view", tag, "-R", REPOSITORY, "--json", "assets,targetCommitish,isDraft")
    names = {asset["name"] for asset in release["assets"]}
    expected = expected_assets(windows)
    if release["isDraft"] or release["targetCommitish"] != sha or not expected <= names:
        raise Stop(f"{tag} is incomplete: target {release['targetCommitish'][:8]}, missing {sorted(expected - names)}")
    if latest_release() != version:
        raise Stop(f"{tag} was published but is not the latest release")
    asset = LOCAL_ASSET.get((platform.system(), platform.machine()))
    with tempfile.TemporaryDirectory(prefix="pockymoe-release-") as folder:
        wanted = ["SHA256SUMS", "runtime-version.txt"] + ([asset] if asset else [])
        run("gh", "release", "download", tag, "-R", REPOSITORY, "--dir", folder, *[arg for name in wanted for arg in ("-p", name)])
        if Path(folder, "runtime-version.txt").read_text().strip() != version:
            raise Stop(f"{tag} carries a different runtime-version.txt")
        if asset:
            sums = dict(reversed(line.split()) for line in Path(folder, "SHA256SUMS").read_text().splitlines() if line.strip())
            binary = Path(folder, asset)
            if hashlib.sha256(binary.read_bytes()).hexdigest() != sums.get(asset, "").lstrip("*"):
                raise Stop(f"{asset} does not match SHA256SUMS")
            binary.chmod(0o755)
            reported = run(str(binary), "version", cwd=folder).stdout.strip()
            if version not in reported:
                raise Stop(f"{asset} reports {reported!r}, not {version}")
            say(f"  {asset}: checksum matches, reports {reported}")
    say(f"  {tag}: {len(names)} assets ({platforms_text(WINDOWS_ASSET in names)}), latest, target {sha[:8]}")


def release(args):
    branch = git("rev-parse", "--abbrev-ref", "HEAD")
    number = open_pull_request(branch) if branch != "main" else None
    latest, ui = preflight(number)
    version = next_version(latest, args.version)
    windows = build_windows(latest, args.windows)
    if not windows:
        require_tolerant_updater()
    started = time.time()
    say(f"releasing {version} for {platforms_text(windows)} (latest published: {latest}; shared UI {ui[:8]})")
    git("fetch", "-q", "origin", "main")
    if branch == "main":
        branch = f"release/{version}"
        git("checkout", "-q", "-b", branch, "origin/main")
    elif run("git", "merge", "--no-edit", "-q", "origin/main", check=False).returncode != 0:
        run("git", "merge", "--abort", check=False)
        raise Stop("merging origin/main conflicts; merge it on this branch by hand, commit, and run again")
    last = f"v{latest}"
    git("fetch", "--force", "-q", "origin", f"refs/tags/{last}:refs/tags/{last}")
    changed = git("diff", "--name-only", f"{last}...HEAD").split("\n")
    # A version bump alone (an earlier release merged since) is not a device change.
    changed = [p for p in changed if not (p in ("Cargo.toml", "Cargo.lock")
               and only_version_lines(git("diff", "-U0", f"{last}...HEAD", "--", p)))]
    device = device_changes(changed)
    if not device and not args.force:
        raise Stop(f"nothing since {last} changes what devices run (only Web, shared UI, docs or CI): "
                   "merge it normally, Pages deploys the Web. Release anyway only if the owner asked: --force")
    say(f"device-side changes since {last}: {len(device)} file(s), e.g. {', '.join(device[:3]) or 'none (--force)'}")
    paths = prepare(version, args.summary)
    git("add", "--", *paths)
    if git("diff", "--cached", "--name-only"):
        git("commit", "-q", "-m", f"Release {version}")
    git("push", "-q", "-u", "origin", branch)
    if number is None:
        url = run("gh", "pr", "create", "-R", REPOSITORY, "--base", "main", "--head", branch,
                  "--title", f"Release {version}", "--body-file", str(NOTES)).stdout.strip()
        number = int(url.rsplit("/", 1)[1])
    run("gh", "pr", "merge", str(number), "-R", REPOSITORY, "--auto", "--merge")
    sha = wait_for_merge(number)
    say(f"merged as {sha[:8]}")
    wait_for_gate(sha)
    final_ui = released_ui(sha)
    if final_ui != ui:
        say(f"shared UI pin changed while merging main: {ui[:8]} -> {final_ui[:8]}")
    run_id = dispatch_release(sha, final_ui, args.relay, windows)
    follow_run(run_id)
    verify_release(version, sha, windows)
    say(f"released {version} in {(time.time() - started) / 60:.1f} min. Devices update from Settings → Check/Update.")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("check", help="preflight only")
    ship = commands.add_parser("release", help="bump, merge, release and verify")
    ship.add_argument("--version", help="release this version instead of the next patch")
    ship.add_argument("--summary", help="headline sentence of the notes, instead of the fragments' Summary lines")
    ship.add_argument("--relay", choices=["auto", "deploy", "skip"], default="auto")
    ship.add_argument("--force", action="store_true",
                      help="release although no device-side file changed (only when the owner asked)")
    ship.add_argument("--windows", action="store_true",
                      help="also build and publish Windows x64 (only when the owner asked, or when required)")
    args = parser.parse_args()
    os.chdir(ROOT)
    try:
        if args.command == "check":
            latest, ui = preflight()
            windows = "required (--windows)" if version_key(latest) < version_key(FIRST_WINDOWS_OPTIONAL) else "only with --windows"
            say(f"ready: latest published {latest}, next {next_version(latest)}, Windows build {windows}, "
                f"shared UI {ui[:8]}, nothing else in flight")
        else:
            release(args)
    except Stop as stop:
        say(f"STOPPED: {stop}")
        sys.exit(1)


if __name__ == "__main__":
    main()
