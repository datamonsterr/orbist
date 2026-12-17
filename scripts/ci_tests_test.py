import unittest
from unittest.mock import patch

if __package__:
    from . import ci_tests
else:
    import ci_tests


class Shards(unittest.TestCase):
    def test_rejects_unassigned_stale_and_duplicate_targets(self):
        packages = [{"name": "p", "targets": [{"kind": ["test"], "test": True, "name": "new"}]}]
        with patch.object(ci_tests, "SUITES", {"one": {"p": "new"}}):
            ci_tests.check(packages)
            for inventory in ["", "old", "new new"]:
                with self.subTest(inventory=inventory), self.assertRaises(SystemExit):
                    ci_tests.SUITES["one"]["p"] = inventory
                    ci_tests.check(packages)

    def test_both_matrices_cover_each_package_once(self):
        self.assertEqual(set(ci_tests.SUITES), {"core", "app"})
        for linux in (True, False):
            selected = []
            for suite in ci_tests.SUITES:
                tests, docs = ci_tests.commands(suite, linux)
                self.assertEqual(tests[:6], ["cargo", "nextest", "run", "--locked", "--profile", "ci"])
                self.assertEqual(docs[:5], ["cargo", "test", "--locked", "--no-fail-fast", "--doc"])
                self.assertEqual(tests[6:6 + len(docs[5:])], docs[5:])
                selected.extend(docs[i + 1] for i, arg in enumerate(docs) if arg == "-p")
                if not linux and suite == "core":
                    self.assertEqual(tests[-2:], ["-E", "not package(=xtask) | binary(=n08_installers)"])
                else:
                    self.assertNotIn("-E", tests)
            expected = [p for suite in ci_tests.SUITES.values() for p in suite] if linux else ci_tests.PLATFORM | {"xtask"}
            self.assertCountEqual(selected, expected)
            self.assertEqual(len(selected), len(set(selected)))

    def test_live_journeys_reuse_the_build_and_select_only_one_binary(self):
        for linux in (True, False):
            live = "package(=orbist-engine) & binary(=n03_accounts)"
            tests, docs = ci_tests.commands("core", linux, live)
            self.assertEqual(tests[6:], docs[5:] + ["-E", live, "--test-threads=1"])


if __name__ == "__main__":
    unittest.main()
