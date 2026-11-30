#!/usr/bin/env python3
"""Decide whether a runtime release must deploy the relay first.

The relay is deployed by `relay-deploy.yml`, run by hand or as the relay step
of a runtime release. The deployed commit is the head of the newest run whose
"Deploy Rust relay" job succeeded. The relay needs deploying when files it is
built from changed between that commit and the release. Anything unknown
means deploy: an extra restart is cheap, a device ahead of its relay is not.
"""
import argparse
import json
import subprocess

# The relay crate, the wire types it shares with devices, and how it is deployed.
RELAY_PATHS = (
    "crates/relay/",
    "crates/protocol/",
    "scripts/configure-relay-proxy.py",
    "scripts/check-relay-forwarding.py",
    ".github/workflows/relay-deploy.yml",
)
WORKFLOWS = ("relay-deploy.yml", "runtime-release.yml")
DEPLOY_JOB = "Deploy Rust relay"


def api(path):
    out = subprocess.run(["gh", "api", path], check=True, text=True,
                         stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30).stdout
    return json.loads(out)


def git(*args):
    return subprocess.run(["git", *args], text=True, stdout=subprocess.PIPE,
                          stderr=subprocess.PIPE, timeout=60)


def deployed_sha(repository, query=api):
    """Head SHA of the newest main run in which the relay was deployed, or None."""
    runs = []
    for workflow in WORKFLOWS:
        response = query(f"repos/{repository}/actions/workflows/{workflow}/runs?branch=main&event=workflow_dispatch&per_page=30")
        runs += [r for r in response.get("workflow_runs", []) if r.get("head_branch") == "main"]
    for run in sorted(runs, key=lambda r: (r["created_at"], r["id"]), reverse=True):
        jobs = query(f"repos/{repository}/actions/runs/{run['id']}/jobs?per_page=100").get("jobs", [])
        # A called workflow's job is listed as "<caller job> / <job>".
        if any(j.get("name", "").split(" / ")[-1] == DEPLOY_JOB and j.get("conclusion") == "success" for j in jobs):
            return run["head_sha"]
    return None


def relay_changed(paths):
    return any(p == prefix or (prefix.endswith("/") and p.startswith(prefix)) for p in paths for prefix in RELAY_PATHS)


def plan(mode, channel, head, deployed, changed_paths):
    """(deploy, reason). `changed_paths` is None when the diff cannot be taken."""
    if channel != "latest":
        return False, "not a publishing run"
    if mode == "skip":
        return False, "relay=skip"
    if mode == "deploy":
        return True, "relay=deploy"
    if deployed is None:
        return True, "no earlier relay deployment found"
    if deployed == head:
        return False, f"the relay already runs {head}"
    if changed_paths is None:
        return True, f"cannot compare with the deployed commit {deployed}"
    if relay_changed(changed_paths):
        return True, f"relay code changed since the deployed commit {deployed}"
    return False, f"no relay change since the deployed commit {deployed}"


def changed_since(deployed, head):
    if git("merge-base", "--is-ancestor", deployed, head).returncode != 0:
        return None
    diff = git("diff", "--name-only", f"{deployed}..{head}")
    return diff.stdout.split("\n") if diff.returncode == 0 else None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", required=True)
    parser.add_argument("--head", required=True)
    parser.add_argument("--mode", required=True, choices=["auto", "deploy", "skip"])
    parser.add_argument("--channel", required=True)
    parser.add_argument("--github-output")
    args = parser.parse_args()
    deployed = paths = None
    if args.mode == "auto" and args.channel == "latest":
        try:
            deployed = deployed_sha(args.repository)
        except (subprocess.SubprocessError, ValueError, KeyError):
            deployed = None
        if deployed and deployed != args.head:
            paths = changed_since(deployed, args.head)
    deploy, reason = plan(args.mode, args.channel, args.head, deployed, paths)
    print(f"Relay: {'deploy' if deploy else 'no deployment'} ({reason})", flush=True)
    if args.github_output:
        with open(args.github_output, "a", encoding="utf-8") as out:
            out.write(f"deploy={'true' if deploy else 'false'}\n")


if __name__ == "__main__":
    main()
