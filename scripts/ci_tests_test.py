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

    def test_platform_packages_match_doctests(self):
        packages = set()
        for name, suite in ci_tests.SUITES.items():
            if ci_tests.PLATFORM.intersection(suite):
                args = ci_tests.command(name, False)
                packages.update(args[i + 1] for i, arg in enumerate(args) if arg == "-p")
        self.assertEqual(packages, ci_tests.PLATFORM)
        self.assertEqual(set(ci_tests.command("docs", False)[5:]), packages | {"-p"})
        self.assertIn("--workspace", ci_tests.command("docs", True))

    def test_split_binaries_selected_at_build_time(self):
        for name, suite in ci_tests.SUITES.items():
            if not {"orbist-desktop", "orbist-headless"}.intersection(suite):
                continue
            self.assertEqual(len(suite), 1)
            args = ci_tests.command(name, True)
            targets = next(iter(suite.values())).split()
            self.assertEqual("--lib" in args, any(t.startswith("lib:") for t in targets))
            self.assertEqual([args[i + 1] for i, arg in enumerate(args) if arg == "--bin"],
                             [t[4:] for t in targets if t.startswith("bin:")])
            self.assertEqual([args[i + 1] for i, arg in enumerate(args) if arg == "--test"],
                             [t for t in targets if ":" not in t])


if __name__ == "__main__":
    unittest.main()
