#!/usr/bin/env python3
"""Fail closed unless the final SHA's trusted aggregate succeeded.

Only the named aggregate job matters. A visible quarantine failure must not
turn a successful aggregate into a publication failure.

The aggregate counts from the push run on main, or, while that run has not
finished, from the pull request that became this commit when the two trees
are identical: the same files were already checked, so waiting for main to
check them again only delays publication. A push run that finished without
success always blocks.
"""
import argparse
import hashlib
import json
import re
import subprocess

CONFIG = {
    "dufangshi/pockymoe": ("ci.yml", "PR checks complete"),
    "dufangshi/pockymoe-app": ("client-checks.yml", "Client checks complete"),
}


def api(path):
    try:
        response = subprocess.run(["gh", "api", path], check=True, text=True,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=30)
        return json.loads(response.stdout)
    except (subprocess.SubprocessError, ValueError):
        raise RuntimeError("Cannot verify required CI aggregate: GitHub query failed; publication is blocked") from None


def require_aggregate(repository, sha, override_reason=None, query=api):
    if repository not in CONFIG or not re.fullmatch(r"[0-9a-f]{40}", sha):
        raise RuntimeError("Required CI aggregate needs a known repository and full final SHA")
    workflow, check = CONFIG[repository]
    if override_reason is not None:
        if not override_reason.strip():
            raise RuntimeError("Emergency CI override requires a non-empty reason")
        # Never print arbitrary user text, which might contain private data.
        digest = hashlib.sha256(override_reason.encode()).hexdigest()
        print(f"EMERGENCY CI OVERRIDE (--allow-unchecked-ci): {check} bypassed for {sha}; reason SHA256={digest}", flush=True)
        return
    response = query(f"repos/{repository}/actions/workflows/{workflow}/runs?head_sha={sha}&branch=main&event=push&per_page=100")
    runs = [r for r in response.get("workflow_runs", []) if r.get("head_sha") == sha
            and r.get("event") == "push" and r.get("head_branch") == "main"
            and r.get("head_repository", {}).get("full_name") == repository
            and r.get("path", "").split("@")[0] == f".github/workflows/{workflow}"]
    message = f"Publication blocked: {check} must pass on the final main SHA {sha}. Wait for or repair that aggregate; quarantine is not a gate. Emergency use requires explicit --allow-unchecked-ci REASON."
    if runs:
        latest = max(runs, key=lambda r: (r["created_at"], r["id"]))
        state = aggregate_state(repository, latest, check, query)
        if state == "success":
            print(f"Required aggregate passed: {check}; final SHA {sha}; run {latest['id']}, attempt {latest.get('run_attempt', 1)}", flush=True)
            return
        if state == "failed":
            raise RuntimeError(message)
    # No verdict from main yet: accept the merged pull request's own aggregate
    # when it checked exactly these files.
    accepted = identical_pull_request_run(repository, workflow, check, sha, query)
    if accepted is None:
        raise RuntimeError(message)
    print(f"Required aggregate passed: {check}; final SHA {sha} has the same tree as pull request #{accepted[0]} head {accepted[1]}; run {accepted[2]}, attempt {accepted[3]}", flush=True)


def aggregate_state(repository, run, check, query):
    """success, failed (finished without success) or pending."""
    attempt = run.get("run_attempt", 1)
    jobs = query(f"repos/{repository}/actions/runs/{run['id']}/attempts/{attempt}/jobs?per_page=100").get("jobs", [])
    selected = [j for j in jobs if j.get("name") == check]
    if len(selected) == 1 and selected[0].get("status") == "completed":
        return "success" if selected[0].get("conclusion") == "success" else "failed"
    if run.get("status") == "completed":
        # The run ended and the aggregate never reported: nothing will change.
        return "failed"
    return "pending"


def identical_pull_request_run(repository, workflow, check, sha, query):
    """(number, head SHA, run id, attempt) of a same-repository pull request that
    was merged as `sha`, whose head has the same tree and whose aggregate passed."""
    tree = query(f"repos/{repository}/git/commits/{sha}").get("tree", {}).get("sha")
    if not tree:
        return None
    for pull in query(f"repos/{repository}/commits/{sha}/pulls?per_page=100"):
        head = pull.get("head", {})
        head_sha = head.get("sha", "")
        if (pull.get("merge_commit_sha") != sha or not pull.get("merged_at")
                or pull.get("base", {}).get("ref") != "main"
                or pull.get("base", {}).get("repo", {}).get("full_name") != repository
                or (head.get("repo") or {}).get("full_name") != repository
                or not re.fullmatch(r"[0-9a-f]{40}", head_sha)):
            continue
        # Identical trees mean the pull request was up to date with main when it
        # merged, so the files its checks saw are the files of this commit.
        if query(f"repos/{repository}/git/commits/{head_sha}").get("tree", {}).get("sha") != tree:
            continue
        response = query(f"repos/{repository}/actions/workflows/{workflow}/runs?head_sha={head_sha}&event=pull_request&per_page=100")
        runs = [r for r in response.get("workflow_runs", []) if r.get("head_sha") == head_sha
                and r.get("event") == "pull_request"
                and r.get("head_repository", {}).get("full_name") == repository
                and r.get("path", "").split("@")[0] == f".github/workflows/{workflow}"]
        if not runs:
            continue
        latest = max(runs, key=lambda r: (r["created_at"], r["id"]))
        if aggregate_state(repository, latest, check, query) == "success":
            return pull.get("number"), head_sha, latest["id"], latest.get("run_attempt", 1)
    return None


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repository", required=True, choices=CONFIG)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--allow-unchecked-ci", metavar="REASON")
    args = parser.parse_args()
    try:
        require_aggregate(args.repository, args.sha, args.allow_unchecked_ci)
    except RuntimeError as error:
        parser.exit(1, str(error) + "\n")


if __name__ == "__main__":
    main()
