import subprocess
import unittest
from pathlib import Path
from textwrap import dedent
from unittest.mock import patch

if __package__:
    from . import ci_tests
else:
    import ci_tests


class Runners(unittest.TestCase):
    def test_local_runners_are_opt_in_and_exclude_forks(self):
        workflows = Path(__file__).resolve().parents[1] / ".github/workflows"
        ci = (workflows / "ci.yml").read_text()
        for path in workflows.glob("*.yml"):
            workflow = path.read_text()
            if path.name != "release.yml":
                self.assertNotIn("blacksmith-", workflow, path)
            self.assertNotRegex(workflow, r"vars\.ORBIST_RUNNER_(?!DAT_1\b|DAT_HOME\b)", path)
        self.assertNotIn("ORBIST_RUNNER_", (workflows.parents[1] / "scripts/release-setup").read_text())
        routes = [line for line in ci.splitlines() if "runs-on:" in line and "vars." in line]
        self.assertEqual(len(routes), 2)
        for route in routes:
            self.assertIn("(github.event_name != 'pull_request' || github.event.pull_request.head.repo.full_name == github.repository)", route)
            self.assertIn("|| 'ubuntu-24.04'", route)
        self.assertIn("vars.ORBIST_RUNNER_DAT_1 == 'dat-1'", routes[0])
        self.assertIn("github.event_name != 'workflow_dispatch' && github.ref_type != 'tag'", routes[0])
        self.assertIn("runs-on: *linux", ci.split("\n  check:")[1])
        self.assertIn("matrix.first == 'two_machines'", routes[1])
        self.assertIn("vars.ORBIST_RUNNER_DAT_HOME == 'dat-home'", routes[1])
        model = ci.split("\n  model-sweep:")[1].split("\n  journeys:")[0]
        self.assertEqual(model.count("first: two_machines"), 1)
        self.assertIn("CARGO_TARGET_DIR=$HOME/.cache/orbist/model", model)
        self.assertIn("actions/ci-rust-cache\n        if: runner.environment == 'github-hosted'", model)


class Scope(unittest.TestCase):
    def setUp(self):
        edges = {
            "desktop": ["headless"], "headless": ["engine"], "engine": ["fleet"],
            "fleet": ["engine"], "sim": [], "xtask": [],
        }
        self.metadata = {"workspace_root": "/repo", "packages": [
            {"name": name if name == "xtask" else "orbist-" + name,
             "manifest_path": f"/repo/crates/{name}/Cargo.toml",
             "dependencies": [{"name": "orbist-" + dep} for dep in deps]}
            for name, deps in edges.items()
        ]}

    def select(self, *paths):
        return ci_tests.selection(self.metadata, paths)

    def test_only_journeys_skip_docs_and_native_sources(self):
        expected = dict(self.select(), run_journeys=False)
        for path in ("docs/product.md", "docs/infinitary-coverage.md", "docs/adr/example.md",
                     "ios/Infinitary/InfinitaryApp/CardLogView.swift", "android/app/src/main/App.kt",
                     "android/kit/src/test/PhoneTest.kt", "scripts/test-ios-phone", "CHANGELOG.md"):
            with self.subTest(path=path):
                self.assertEqual(self.select(path), expected)
                self.assertEqual(self.select(path, "crates/sim/src/lib.rs"), expected)
                self.assertEqual(self.select(path, "crates/fleet/src/lib.rs"), self.select())

    def test_journey_inputs_override_irrelevant_paths(self):
        for path in ("docs/acceptance.md", "docs/generate-infinitary-coverage.py", "docs/assets/data.md",
                     "android/build.gradle.kts", "ios/Infinitary/InfinitaryKit/Package.swift",
                     ".agents/skills/multidevice-test/scripts/ci-journeys", ".github/workflows/journeys.yml",
                     "crates/sim/build.rs", "crates/sim/unknown", "unknown.md"):
            with self.subTest(path=path):
                self.assertTrue(self.select(path, "README.md")["run_journeys"])

    def test_transitive_dependents_and_cycles(self):
        self.assertEqual(self.select("crates/fleet/src/lib.rs"), self.select())
        selected = self.select("crates/desktop/src/lib.rs")
        self.assertEqual(selected["suites"], ["app"])
        self.assertEqual(selected["platform"], [])
        for key in ("run_windows", "run_release", "run_journeys"):
            self.assertTrue(selected[key])
        for key in ("run_model", "run_platform"):
            self.assertFalse(selected[key])
        selected = self.select("crates/headless/src/lib.rs", "crates/sim/tests/a.rs")
        self.assertEqual(selected["suites"], ["core", "app"])
        self.assertEqual([job["suite"] for job in selected["platform"]], ["app", "app"])
        self.assertFalse(any(self.select("docs/development.md").values()))

    def test_shared_unknown_or_unavailable_inputs_run_everything(self):
        full = self.select()
        self.assertEqual(len(full["platform"]), 6)
        self.assertTrue(all(full.values()))
        for path in ("Cargo.lock", "Cargo.toml", "rust-toolchain", "rust-toolchain.toml", ".cargo/config",
                     ".config/nextest.toml", ".github/actions/tool", "scripts/check", "packaging/app",
                     "fixtures/test", "assets/pic", "unknown", "docs/acceptance.md",
                     "crates/removed/src/lib.rs", "crates/desktop/assets/pic", "crates/sim/tests/fixtures/data",
                     "crates/sim/Cargo.toml"):
            with self.subTest(path=path):
                self.assertEqual(self.select("crates/sim/src/lib.rs", path), full)

    def test_check_requires_the_selected_jobs_and_rejects_missing_flags(self):
        workflow = (Path(__file__).resolve().parents[1] / ".github/workflows/ci.yml").read_text()
        script = workflow.split("Verify required job results\n        run: |\n")[1].split("\n\n")[0]
        script = dedent(script)
        for path in ("unknown", "docs/development.md", "docs/product.md", "crates/desktop/src/lib.rs"):
            flags = self.select(path)
            check = script
            for key, value in flags.items():
                check = check.replace("${{ needs.scope.outputs." + key + " }}", str(value).lower())
            for job, key in {"scope": None, "lint": None, "linux": "run_linux", "platform": "run_platform",
                             "windows-desktop": "run_windows", "model-sweep": "run_model", "journeys": "run_journeys",
                             "release-build": "run_release", "release-boundary": "run_release"}.items():
                result = "success" if not key or flags[key] else "skipped"
                check = check.replace("${{ needs." + job + ".result }}", result)
            subprocess.run(["bash", "-ec", check], check=True)
            for invalid in (check.replace("success", "skipped", 1),
                            check.replace('verify_result "true" "success"', 'verify_result "true" "skipped"'),
                            check.replace('verify_result "false"', 'verify_result ""')):
                if invalid != check:
                    self.assertNotEqual(subprocess.run(["bash", "-ec", invalid]).returncode, 0)

    @patch("subprocess.check_output")
    def test_only_pr_uses_diff_and_includes_both_sides_of_renames(self, diff):
        with patch.dict("os.environ", CHECK_BASE="abc") as env:
            for event in ("schedule", "push", "workflow_dispatch", "workflow_call"):
                env["GITHUB_EVENT_NAME"] = event
                self.assertEqual(ci_tests.changed_files(), [])
            env["GITHUB_EVENT_NAME"] = "pull_request"
            env["CHECK_BASE"] = "000"
            self.assertEqual(ci_tests.changed_files(), [])
            diff.assert_not_called()
            env["CHECK_BASE"] = "abc"
            diff.return_value = b"old\0new\nname\0"
            self.assertEqual(ci_tests.changed_files(), ["old", "new\nname"])
            diff.assert_called_once_with(["git", "diff", "--name-only", "--no-renames", "-z", "abc", "HEAD", "--"])
            diff.side_effect = ci_tests.subprocess.CalledProcessError(128, "git")
            self.assertEqual(ci_tests.changed_files(), [])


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
        self.assertEqual(set(ci_tests.PLATFORM["darwin"]), {"core", "fleet", "app"})
        self.assertEqual(set(ci_tests.PLATFORM["win32"]), {"core", "fleet", "app"})
        for platform in ("linux", "darwin", "win32"):
            selected = []
            suites = ci_tests.SUITES if platform == "linux" else ci_tests.PLATFORM[platform]
            for suite in suites:
                tests, docs = ci_tests.commands(suite, platform)
                self.assertFalse(any(arg.startswith("--test-threads") for arg in tests))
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

    def test_macos_engine_has_a_dedicated_runner(self):
        self.assertEqual(ci_tests.PLATFORM["darwin"]["core"], {"orbist-engine"})
        self.assertEqual(ci_tests.PLATFORM["darwin"]["fleet"], {"orbist-fleet", "orbist-net", "orbist-protocol"})

    def test_windows_fleet_has_a_dedicated_runner(self):
        tests, docs = ci_tests.commands("fleet", "win32")
        self.assertEqual(docs[5:], ["-p", "orbist-fleet"])
        self.assertEqual(tests[6:], ["-p", "orbist-fleet"])

    def test_live_journeys_reuse_the_build_and_select_only_one_binary(self):
        for platform in ("linux", "darwin", "win32"):
            live = "package(=orbist-engine) & binary(=n03_accounts)"
            tests, docs = ci_tests.commands("core", platform, live)
            self.assertIn("orbist-engine", docs)
            self.assertEqual(tests[6:], docs[5:] + ["-E", live, "--test-threads=1"])


if __name__ == "__main__":
    unittest.main()
