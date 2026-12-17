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

    def test_each_os_covers_every_required_package_once(self):
        platform_packages = {
            "orbist-engine", "orbist-fleet", "orbist-net", "orbist-protocol",
            "orbist-store", "orbist-headless", "xtask",
        }
        self.assertEqual(set(ci_tests.SUITES), {"core", "app"})
        self.assertEqual(set(ci_tests.PLATFORM["darwin"]), {"core", "app"})
        self.assertEqual(set(ci_tests.PLATFORM["win32"]), {"core", "fleet", "app"})
        for platform in ("linux", "darwin", "win32"):
            selected = []
            suites = ci_tests.SUITES if platform == "linux" else ci_tests.PLATFORM[platform]
            for suite in suites:
                tests, docs = ci_tests.commands(suite, platform)
                self.assertEqual(tests[:6], ["cargo", "nextest", "run", "--locked", "--profile", "ci"])
                self.assertEqual(docs[:5], ["cargo", "test", "--locked", "--no-fail-fast", "--doc"])
                self.assertEqual(tests[6:6 + len(docs[5:])], docs[5:])
                selected.extend(docs[i + 1] for i, arg in enumerate(docs) if arg == "-p")
                if platform != "linux" and "xtask" in docs:
                    self.assertEqual(tests[tests.index("-E") + 1], "not package(=xtask) | binary(=n08_installers)")
                else:
                    self.assertNotIn("-E", tests)
            expected = {p for group in ci_tests.SUITES.values() for p in group} if platform == "linux" else platform_packages
            self.assertCountEqual(selected, expected)

    def test_windows_engine_and_fleet_compile_separately(self):
        self.assertEqual(ci_tests.PLATFORM["win32"]["core"], {"orbist-engine"})
        self.assertEqual(ci_tests.PLATFORM["win32"]["fleet"],
                         {"orbist-fleet", "orbist-net", "orbist-protocol", "xtask"})
        self.assertEqual(ci_tests.PLATFORM["win32"]["app"], {"orbist-headless", "orbist-store"})

    def test_live_journeys_reuse_the_build_and_select_only_one_binary(self):
        for platform in ("linux", "darwin", "win32"):
            live = "package(=orbist-engine) & binary(=n03_accounts)"
            tests, docs = ci_tests.commands("core", platform, live)
            self.assertIn("orbist-engine", docs)
            self.assertEqual(tests[6:], docs[5:] + ["-E", live, "--test-threads=1"])


if __name__ == "__main__":
    unittest.main()
