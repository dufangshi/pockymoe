#!/usr/bin/env python3
import importlib.util
import pathlib
import unittest

spec = importlib.util.spec_from_file_location("relay_deployed", pathlib.Path(__file__).with_name("relay-deployed.py"))
relay = importlib.util.module_from_spec(spec)
spec.loader.exec_module(relay)
A, B = "a" * 40, "b" * 40


class PlanTests(unittest.TestCase):
    def test_only_a_publishing_run_deploys(self):
        self.assertFalse(relay.plan("deploy", "dry-run", A, None, None)[0])
        self.assertFalse(relay.plan("skip", "latest", A, B, ["crates/relay/src/lib.rs"])[0])
        self.assertTrue(relay.plan("deploy", "latest", A, A, [])[0])

    def test_auto_deploys_for_relay_code_and_when_unsure(self):
        self.assertTrue(relay.plan("auto", "latest", A, B, ["docs/x.md", "crates/relay/src/route_acl.rs"])[0])
        self.assertTrue(relay.plan("auto", "latest", A, B, ["crates/protocol/src/org.rs"])[0])
        self.assertTrue(relay.plan("auto", "latest", A, B, [".github/workflows/relay-deploy.yml"])[0])
        self.assertTrue(relay.plan("auto", "latest", A, None, None)[0])
        self.assertTrue(relay.plan("auto", "latest", A, B, None)[0])

    def test_auto_skips_when_nothing_the_relay_is_built_from_changed(self):
        self.assertFalse(relay.plan("auto", "latest", A, B, ["apps/supervisor-web/src/x.tsx", "crates/runtime/src/a.rs", "crates/relay-notes.md", ""])[0])
        self.assertFalse(relay.plan("auto", "latest", A, A, None)[0])

    def test_deployed_commit_is_the_newest_run_whose_deploy_job_succeeded(self):
        runs = {
            "relay-deploy.yml": [dict(id=1, created_at="2026-11-30T01:00:00Z", head_sha=A, head_branch="main"),
                                 dict(id=3, created_at="2026-11-30T03:00:00Z", head_sha="c" * 40, head_branch="main")],
            "runtime-release.yml": [dict(id=2, created_at="2026-11-30T02:00:00Z", head_sha=B, head_branch="main"),
                                    dict(id=4, created_at="2026-11-30T04:00:00Z", head_sha="d" * 40, head_branch="feature")],
        }
        jobs = {1: [dict(name="Deploy Rust relay", conclusion="success")],
                2: [dict(name="Relay / Deploy Rust relay", conclusion="success")],
                3: [dict(name="Package Rust relay (build only)", conclusion="success"), dict(name="Build relay native", conclusion="success")],
                4: [dict(name="Relay / Deploy Rust relay", conclusion="success")]}

        def query(path):
            for workflow, value in runs.items():
                if f"/workflows/{workflow}/runs" in path:
                    return {"workflow_runs": value}
            return {"jobs": jobs[int(path.split("/runs/")[1].split("/")[0])]}
        # Run 4 is not on main and run 3 only built: the release run 2 deployed last.
        self.assertEqual(relay.deployed_sha("o/r", query), B)
        jobs[2] = [dict(name="Relay / Deploy Rust relay", conclusion="failure")]
        self.assertEqual(relay.deployed_sha("o/r", query), A)
        jobs[1] = []
        self.assertIsNone(relay.deployed_sha("o/r", query))


if __name__ == "__main__":
    unittest.main()
