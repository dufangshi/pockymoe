import contextlib
import io
import unittest
from unittest.mock import Mock
from required_aggregate import covered_by_pull_request, require_aggregate

class AggregateTests(unittest.TestCase):
    sha = 'a' * 40
    def run_data(self, **changes):
        run = dict(head_sha=self.sha, event='push', head_branch='main', head_repository={'full_name':'dufangshi/pockymoe-app'}, path='.github/workflows/client-checks.yml', created_at='2026-11-04T00:00:00Z', id=1, run_attempt=2)
        run.update(changes)
        return run
    def check(self, runs, jobs):
        # The push run and its jobs; nothing was merged from a pull request.
        def answer(path):
            if 'event=push' in path: return {'workflow_runs': runs}
            if '/jobs' in path: return {'jobs': jobs}
            return [] if path.endswith('/pulls?per_page=100') else {}
        query = Mock(side_effect=answer)
        with contextlib.redirect_stdout(io.StringIO()):
            require_aggregate('dufangshi/pockymoe-app', self.sha, query=query)
        return query
    def test_aggregate_success_ignores_quarantine_failure(self):
        q = self.check([self.run_data(conclusion='failure')], [{'name':'Client checks complete','status':'completed','conclusion':'success'}, {'name':'Quarantine (non-required)','status':'completed','conclusion':'failure'}])
        self.assertTrue(any('/attempts/2/jobs' in call.args[0] for call in q.call_args_list))
    def test_missing_failed_and_pending_aggregate_block(self):
        for jobs in [[], [{'name':'Client checks complete','status':'completed','conclusion':'failure'}], [{'name':'Client checks complete','status':'in_progress','conclusion':None}]]:
            with self.assertRaisesRegex(RuntimeError, 'Publication blocked'):
                self.check([self.run_data()], jobs)
    def test_untrusted_or_other_sha_checks_do_not_count(self):
        for run in [self.run_data(event='pull_request'), self.run_data(head_sha='b'*40), self.run_data(head_repository={'full_name':'someone/fork'}), self.run_data(path='.github/workflows/other.yml')]:
            with self.assertRaises(RuntimeError): self.check([run], [])
    def pull_case(self, *, head_tree='t1', pr_run=None, pr_jobs=None, push_runs=(), push_jobs=None, pull=None):
        """Answers for the queries of one check, keyed by a fragment of the path."""
        head = 'c' * 40
        pull = dict(dict(number=7, merge_commit_sha=self.sha, merged_at='2026-11-30T00:00:00Z', base={'ref':'main','repo':{'full_name':'dufangshi/pockymoe-app'}},
                         head={'sha':head,'repo':{'full_name':'dufangshi/pockymoe-app'}}), **(pull or {}))
        pr_run = self.run_data(head_sha=head, event='pull_request', head_branch='feat', id=9, run_attempt=1) if pr_run is None else pr_run
        pr_jobs = [{'name':'Client checks complete','status':'completed','conclusion':'success'}] if pr_jobs is None else pr_jobs
        def query(path):
            if 'event=push' in path: return {'workflow_runs': list(push_runs)}
            if 'event=pull_request' in path: return {'workflow_runs': [pr_run] if pr_run else []}
            if path.endswith(f'/git/commits/{self.sha}'): return {'tree': {'sha': 't1'}}
            if path.endswith(f'/git/commits/{head}'): return {'tree': {'sha': head_tree}}
            if path.endswith('/pulls?per_page=100'): return [pull]
            if '/runs/9/' in path: return {'jobs': pr_jobs}
            if '/runs/1/' in path: return {'jobs': push_jobs or []}
            raise AssertionError(path)
        with contextlib.redirect_stdout(io.StringIO()) as output:
            require_aggregate('dufangshi/pockymoe-app', self.sha, query=query)
        return output.getvalue()
    def test_identical_tree_pull_request_counts_while_main_has_no_verdict(self):
        self.assertIn('pull request #7', self.pull_case())
        pending = self.run_data(status='in_progress')
        self.assertIn('pull request #7', self.pull_case(push_runs=[pending], push_jobs=[{'name':'Client checks complete','status':'in_progress','conclusion':None}]))
    def test_pull_request_does_not_count_unless_it_checked_these_files(self):
        fork = {'head': {'sha': 'c' * 40, 'repo': {'full_name': 'someone/fork'}}}
        for case in [dict(head_tree='t2'), dict(pull=fork), dict(pull={'merge_commit_sha': 'd' * 40}), dict(pull={'merged_at': None}),
                     dict(pull={'base': {'ref': 'release', 'repo': {'full_name': 'dufangshi/pockymoe-app'}}}), dict(pr_run=False),
                     dict(pr_jobs=[{'name':'Client checks complete','status':'completed','conclusion':'failure'}]),
                     dict(pr_jobs=[{'name':'Client checks complete','status':'in_progress','conclusion':None}])]:
            with self.assertRaisesRegex(RuntimeError, 'Publication blocked'): self.pull_case(**case)
    def test_a_red_main_rerun_of_an_identical_tree_does_not_block(self):
        # Main's push run checked the same files again and went red (a flaky
        # test): the pull request already covered this tree, so it counts.
        failed = [{'name':'Client checks complete','status':'completed','conclusion':'failure'}]
        output = self.pull_case(push_runs=[self.run_data(status='completed')], push_jobs=failed)
        self.assertIn('pull request #7', output)
        self.assertIn('main push run 1 is failed', output)
        self.assertIn('pull request #7', self.pull_case(push_runs=[self.run_data(status='completed')], push_jobs=[]))
    def test_a_red_main_run_blocks_when_no_pull_request_covers_the_tree(self):
        failed = [{'name':'Client checks complete','status':'completed','conclusion':'failure'}]
        for case in [dict(head_tree='t2'), dict(pr_jobs=failed), dict(pr_run=False)]:
            with self.assertRaisesRegex(RuntimeError, 'Publication blocked'):
                self.pull_case(push_runs=[self.run_data(status='completed')], push_jobs=failed, **case)
    def test_main_ci_skips_only_a_tree_a_passing_pull_request_checked(self):
        head = 'c' * 40
        def query(tree, conclusion):
            pull = dict(number=7, merge_commit_sha=self.sha, merged_at='x', base={'ref':'main','repo':{'full_name':'dufangshi/pockymoe-app'}},
                        head={'sha':head,'repo':{'full_name':'dufangshi/pockymoe-app'}})
            def answer(path):
                if 'event=pull_request' in path: return {'workflow_runs': [self.run_data(head_sha=head, event='pull_request', id=9, run_attempt=1)]}
                if path.endswith(f'/git/commits/{self.sha}'): return {'tree': {'sha': 't1'}}
                if path.endswith(f'/git/commits/{head}'): return {'tree': {'sha': tree}}
                if path.endswith('/pulls?per_page=100'): return [pull]
                if '/runs/9/' in path: return {'jobs': [{'name':'Client checks complete','status':'completed','conclusion':conclusion}]}
                raise AssertionError(path)
            return answer
        self.assertEqual(covered_by_pull_request('dufangshi/pockymoe-app', self.sha, query('t1', 'success')), (7, head, 9, 1))
        self.assertIsNone(covered_by_pull_request('dufangshi/pockymoe-app', self.sha, query('t2', 'success')))
        self.assertIsNone(covered_by_pull_request('dufangshi/pockymoe-app', self.sha, query('t1', 'failure')))
        with self.assertRaises(RuntimeError): covered_by_pull_request('dufangshi/pockymoe-app', 'short', query('t1', 'success'))
    def test_newer_failure_replaces_old_success(self):
        latest=self.run_data(id=2,created_at='2026-11-04T01:00:00Z')
        with self.assertRaises(RuntimeError): self.check([self.run_data(),latest], [])
    def test_emergency_override_is_explicit_and_does_not_echo_reason(self):
        output=io.StringIO()
        with contextlib.redirect_stdout(output):
            require_aggregate('dufangshi/pockymoe-app', self.sha, 'private incident detail', query=Mock(side_effect=AssertionError))
        self.assertIn('EMERGENCY CI OVERRIDE', output.getvalue())
        self.assertNotIn('private incident detail', output.getvalue())
        with self.assertRaises(RuntimeError): require_aggregate('dufangshi/pockymoe-app', self.sha, '')

if __name__ == '__main__': unittest.main()
