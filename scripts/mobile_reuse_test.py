import unittest
from unittest.mock import patch

from scripts import mobile_reuse


class MobileReuse(unittest.TestCase):
    def setUp(self):
        self.pr = dict(merged_at="today", merge_commit_sha="main", base=dict(ref="main"),
                       head=dict(sha="head", repo=dict(full_name="repo")), number=7)
        self.run = dict(id=12, run_attempt=1, head_sha="head", conclusion="success",
                        event="pull_request", display_title="PR #7 " + "a" * 40,
                        head_repository=dict(full_name="repo"))
        self.tested = dict(tree=dict(sha="tree"), parents=[dict(sha="head")])
        self.jobs = [dict(name=name, conclusion="success") for name in ("host", "device", "ios")]

    def check(self, head_tree="tree"):
        with patch.object(mobile_reuse, "api", side_effect=[
            [self.pr], dict(tree=dict(sha="tree")), dict(tree=dict(sha=head_tree)),
            dict(workflow_runs=[self.run]), self.tested, dict(jobs=self.jobs)
        ]):
            return mobile_reuse.verified("repo", "main", "ios")

    def test_same_tree(self):
        self.assertTrue(self.check())

    def test_unverified_trees(self):
        self.assertFalse(self.check("different"))
        self.tested["tree"]["sha"] = "different"
        self.assertFalse(self.check())

    def test_skipped_or_failed(self):
        self.jobs[0]["conclusion"] = "skipped"
        self.assertFalse(self.check())
        self.run["conclusion"] = "failure"
        self.assertFalse(self.check())

    def test_fork(self):
        self.pr["head"]["repo"]["full_name"] = "fork"
        self.assertFalse(self.check())

    def test_api_failure(self):
        with patch.object(mobile_reuse, "api", side_effect=OSError), patch("builtins.print") as log:
            mobile_reuse.main("ios")
            self.assertNotIn(unittest.mock.call("verified=true"), log.mock_calls)
