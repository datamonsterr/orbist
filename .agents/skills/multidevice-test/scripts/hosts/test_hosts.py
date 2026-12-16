#!/usr/bin/env python3
"""Stdlib unittest suite for multidevice-test host tooling."""

from __future__ import annotations

import importlib.machinery
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HOSTS_DIR = Path(__file__).resolve().parent
sys.path.insert(0, str(HOSTS_DIR))
import lib  # noqa: E402


def load_script_module(name: str):
    path = HOSTS_DIR / name
    loader = importlib.machinery.SourceFileLoader(f"hosts_{name.replace('-', '_')}", str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    assert spec is not None
    mod = importlib.util.module_from_spec(spec)
    loader.exec_module(mod)
    return mod


class TestArgParsing(unittest.TestCase):
    def test_reset_args(self) -> None:
        mod = load_script_module("reset")
        ns = mod.parse_args(["real", "--host", "tophost"])
        self.assertEqual(ns.tier, "real")
        self.assertEqual(ns.host, "tophost")
        ns2 = mod.parse_args(["containers"])
        self.assertEqual(ns2.tier, "containers")
        self.assertIsNone(ns2.host)
        with self.assertRaises(SystemExit):
            mod.parse_args(["invalid-tier"])

    def test_init_args(self) -> None:
        mod = load_script_module("init")
        self.assertEqual(mod.parse_args(["real"]).tier, "real")
        self.assertEqual(mod.parse_args(["containers"]).tier, "containers")
        with self.assertRaises(SystemExit):
            mod.parse_args([])

    def test_exec_args(self) -> None:
        mod = load_script_module("exec")
        ns = mod.parse_args(["tophost", "--timeout", "30", "--", "id", "-u"])
        self.assertEqual(ns.host, "tophost")
        self.assertEqual(ns.timeout, 30)
        self.assertEqual(ns.cmd, ["id", "-u"])
        with self.assertRaises(SystemExit):
            mod.parse_args(["tophost", "--"])

    def test_netfault_args(self) -> None:
        mod = load_script_module("netfault")
        ns = mod.parse_args(["tophost", "block-direct", "--ttl", "300"])
        self.assertEqual(ns.action, "block-direct")
        self.assertEqual(ns.ttl, 300)

        ns_drop = mod.parse_args(["c1", "drop-peer", "100.64.0.2"])
        self.assertEqual(ns_drop.value, "100.64.0.2")

        ns_lat = mod.parse_args(["c2", "latency", "150"])
        self.assertEqual(ns_lat.value, "150")

        self.assertEqual(mod.parse_args(["c3", "clear"]).action, "clear")

        # Invalid IP / missing args / out-of-range TTL
        with self.assertRaises(SystemExit):
            mod.parse_args(["c1", "drop-peer", "not-an-ip"])
        with self.assertRaises(SystemExit):
            mod.parse_args(["c1", "latency", "999999"])
        with self.assertRaises(SystemExit):
            mod.parse_args(["c1", "block-direct", "--ttl", "0"])

    def test_install_args(self) -> None:
        mod = load_script_module("install")
        ns = mod.parse_args(["tophost", "https://example.ts.net/update-manifest.json", "--headless"])
        self.assertEqual(ns.host, "tophost")
        self.assertTrue(ns.headless)
        ns_default = mod.parse_args(["tophost", "https://example.ts.net/update-manifest.json"])
        self.assertIsNone(ns_default.headless)
        ns_desktop = mod.parse_args(["tophost", "https://example.ts.net/update-manifest.json", "--desktop"])
        self.assertFalse(ns_desktop.headless)
        ns_scp = mod.parse_args(["c1", "--scp", "/tmp/bins"])
        self.assertEqual(ns_scp.scp, Path("/tmp/bins"))
        with self.assertRaises(SystemExit):
            mod.parse_args(["c1"])

    def test_host_install_kind_mapping(self) -> None:
        self.assertEqual(set(lib.HOST_INSTALL_KIND.keys()), set(lib.ALL_HOSTS))
        self.assertEqual(lib.host_install_kind("thinkbook"), "desktop")
        self.assertFalse(lib.is_headless_host("thinkbook"))
        for host in ("dat-home", "tophost", "c1", "c2", "c3", "s1", "s2"):
            self.assertEqual(lib.host_install_kind(host), "headless", msg=host)
            self.assertTrue(lib.is_headless_host(host), msg=host)

    def test_install_defaults_to_host_role_from_lib(self) -> None:
        mod = load_script_module("install")
        recorded: list[tuple[str, bool]] = []

        def fake_manifest(host, manifest_url, *, install_script, headless):
            recorded.append((host, headless))
            return {"ok": True, "host": host, "mode": "manifest", "install_kind": "headless" if headless else "desktop"}

        with (
            mock.patch.object(mod, "_manifest_install", side_effect=fake_manifest),
            mock.patch.object(lib, "emit_json"),
        ):
            mod.main(["thinkbook", "https://example.ts.net/update-manifest.json"])
            mod.main(["dat-home", "https://example.ts.net/update-manifest.json"])
            mod.main(["tophost", "https://example.ts.net/update-manifest.json"])
            mod.main(["c1", "https://example.ts.net/update-manifest.json"])
            mod.main(["s1", "https://example.ts.net/update-manifest.json"])
            mod.main(["s2", "https://example.ts.net/update-manifest.json"])
            mod.main(["tophost", "https://example.ts.net/update-manifest.json", "--desktop"])
            mod.main(["thinkbook", "https://example.ts.net/update-manifest.json", "--headless"])

        self.assertEqual(
            recorded,
            [
                ("thinkbook", False),
                ("dat-home", True),
                ("tophost", True),
                ("c1", True),
                ("s1", True),
                ("s2", True),
                ("tophost", False),
                ("thinkbook", True),
            ],
        )

    def test_serve_release_args(self) -> None:
        mod = load_script_module("serve-release")
        ns = mod.parse_args(["/some/checkout", "--version", "v0.1.0", "--no-serve"])
        self.assertEqual(ns.target_checkout, Path("/some/checkout"))
        self.assertEqual(ns.version, "v0.1.0")
        self.assertTrue(ns.no_serve)

    def test_phone_args(self) -> None:
        mod = load_script_module("phone")
        self.assertEqual(mod.parse_args(["connect"]).command, "connect")
        self.assertEqual(mod.parse_args(["disconnect"]).command, "disconnect")
        ns_tap = mod.parse_args(["tap", "100", "250"])
        self.assertEqual((ns_tap.x, ns_tap.y), (100, 250))
        self.assertEqual(mod.parse_args(["text", "hello world"]).text, "hello world")
        self.assertEqual(mod.parse_args(["dump"]).command, "dump")
        self.assertEqual(mod.parse_args(["screencap", "out.png"]).out, Path("out.png"))
        self.assertEqual(mod.parse_args(["logcat", "out.log"]).out, Path("out.log"))
        self.assertEqual(mod.parse_args(["install", "app.apk"]).apk, Path("app.apk"))

    def test_collect_logs_args(self) -> None:
        mod = load_script_module("collect-logs")
        ns = mod.parse_args(["tophost", "/tmp/logs", "--canary", "CANARY1", "--canary", "CANARY2"])
        self.assertEqual(ns.host, "tophost")
        self.assertEqual(ns.canary, ["CANARY1", "CANARY2"])


class TestServeRelease(unittest.TestCase):
    def setUp(self) -> None:
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.state = Path(tmp.name)
        self.pid = self.state / "serve-http.pid"
        self.mod = load_script_module("serve-release")
        self.reset = load_script_module("reset")
        self.enterContext(mock.patch.object(lib, "state_dir", return_value=self.state))
        self.enterContext(mock.patch.object(lib, "local_tailscale_info", return_value={"dns_name": "host"}))
        self.emit = self.enterContext(mock.patch.object(lib, "emit_json"))
        self.run = self.enterContext(mock.patch.object(lib, "run_cmd"))
        self.server = self.enterContext(mock.patch.object(subprocess, "Popen")).return_value
        self.server.pid = 12345
        self.server.poll.return_value = None
        self.binary = self.state / "orbist"
        self.binary.write_bytes(b"test")

    def serve(self) -> None:
        self.mod.main([str(self.state), "--binary", str(self.binary)])

    def test_proxy_and_verify_manifest(self) -> None:
        release = self.state / "release-serve"
        url = "https://host:8443/orbist-test-release/update-manifest.json"

        def command(argv, **kwargs):
            if argv[0] == "curl":
                self.assertEqual(argv[-1], url)
                return {"exit_code": 0, "stdout": (release / "update-manifest.json").read_text()}
            return {"exit_code": 0}

        self.run.side_effect = command
        self.serve()
        argv = subprocess.Popen.call_args.args[0]
        self.assertEqual(argv[:3], ["python3", "-m", "http.server"])
        self.assertGreater(int(argv[3]), 0)
        self.assertEqual(argv[4:], ["--bind", "127.0.0.1", "--directory", str(release)])
        self.assertEqual([call.args[0][0] for call in self.run.call_args_list], ["tailscale", "curl"])
        self.assertEqual(self.run.call_args_list[0].args[0], [
            "tailscale", "serve", "--bg", "--https=8443", "--set-path=/orbist-test-release",
            f"http://127.0.0.1:{argv[3]}",
        ])
        self.assertEqual(self.emit.call_args.args[0]["manifest_url"], url)
        self.assertEqual(int(self.pid.read_text()), self.server.pid)
        self.assertTrue((self.state / "serve-http.log").is_file())
        self.server.terminate.assert_not_called()

    def test_wrong_manifest_rolls_back(self) -> None:
        self.run.side_effect = [{"exit_code": 0}, {"exit_code": 0, "stdout": "{}"}]
        with mock.patch.object(lib, "remove_release_mount") as remove, self.assertRaises(SystemExit):
            self.serve()
        self.server.terminate.assert_called_once()
        remove.assert_called_once()
        self.assertFalse(self.pid.exists())
        self.assertFalse(self.emit.call_args.args[0]["ok"])

    def test_container_reset_scopes_cleanup(self) -> None:
        web = {
            "host:8443": {"Handlers": {"/orbist-test-release-other": {}}},
            "host:443": {"Handlers": {"/orbist-test-release": {}}},
        }
        self.run.return_value = {"exit_code": 0, "stdout": json.dumps({"Web": web})}
        self.pid.write_text(str(os.getpid()))
        with mock.patch.object(os, "kill") as kill:
            self.reset._cleanup_our_tailscale_serve()
            kill.assert_not_called()
        self.run.assert_called_once_with(["tailscale", "serve", "status", "--json"], timeout=10)
        self.assertFalse(self.pid.exists())
        web["host:8443"]["Handlers"]["/orbist-test-release"] = {}
        self.run.return_value["stdout"] = json.dumps({"Web": web})
        self.pid.write_text("12345")
        directory = os.fsencode(self.state / "release-serve")
        with (
            mock.patch.object(self.reset, "reset_containers", return_value={"residue_free": True}),
            mock.patch.object(Path, "read_bytes", return_value=b"python3\0-m\0http.server\0" + directory + b"\0"),
            mock.patch.object(os, "kill") as kill,
        ):
            self.reset.main(["containers"])
        kill.assert_called_once_with(12345, self.reset.signal.SIGTERM)
        self.assertFalse(self.pid.exists())
        self.run.assert_called_with(
            ["tailscale", "serve", "--https=8443", "--set-path=/orbist-test-release", "off"], timeout=15
        )

    def test_serve_failure_stops_http_server(self) -> None:
        for error, expected in (
            ("Access denied: serve config denied", {
                "error": "tailscale_serve_denied", "fix": "sudo tailscale set --operator=$USER"
            }),
            ("invalid path", {"error": "invalid path"}),
        ):
            with self.subTest(error=error):
                self.run.return_value = {"exit_code": 1, "stderr": error}
                with self.assertRaises(SystemExit) as caught:
                    self.serve()
                self.assertNotEqual(caught.exception.code, 0)
                self.emit.assert_called_once_with({"ok": False, **expected})
                self.run.assert_called_once()
                self.server.terminate.assert_called_once()
                self.assertFalse(self.pid.exists())
                self.emit.reset_mock()
                self.run.reset_mock()
                self.server.reset_mock()


class TestNftRuleGeneration(unittest.TestCase):
    def _assert_safety_before_drops(self, rules: str) -> None:
        self.assertIn(f"table inet {lib.NFT_TABLE} {{", rules)
        # Split into output and input chains and verify safety accepts precede any drop
        self.assertIn("chain output {", rules)
        self.assertIn("chain input {", rules)
        out_block = rules.split("chain output {")[1].split("chain input {")[0]
        in_block = rules.split("chain input {")[1]

        for chain_name, block in (("output", out_block), ("input", in_block)):
            lines = [ln.strip() for ln in block.splitlines() if ln.strip()]
            drop_indices = [i for i, ln in enumerate(lines) if ln.endswith("drop")]
            first_drop = drop_indices[0] if drop_indices else len(lines)

            for required in (
                "tcp dport 22 accept",
                "tcp sport 22 accept",
                "udp dport 41641 accept",
                "udp sport 41641 accept",
            ):
                self.assertIn(required, lines, f"Missing {required} in {chain_name}")
                idx = lines.index(required)
                self.assertLess(
                    idx,
                    first_drop,
                    f"{required} must appear before any drop in {chain_name}",
                )

        # Ensure no rule ever drops port 22 or 41641
        for line in rules.splitlines():
            if "drop" in line:
                self.assertNotIn("22", line)
                self.assertNotIn("41641", line)

    def test_block_direct_real_uid_scoped(self) -> None:
        rules = lib.build_nft_rules("block-direct", uid=1005)
        self._assert_safety_before_drops(rules)
        self.assertIn('meta skuid 1005 meta oifname != "tailscale0" drop', rules)
        self.assertIn('meta oifname "tailscale0" accept', rules)

    def test_drop_peer_ipv4_real_uid_scoped(self) -> None:
        rules = lib.build_nft_rules("drop-peer", uid=1005, peer="100.64.1.25")
        self._assert_safety_before_drops(rules)
        self.assertIn("meta skuid 1005 ip daddr 100.64.1.25 drop", rules)

    def test_drop_peer_ipv6_container(self) -> None:
        rules = lib.build_nft_rules("drop-peer", uid=None, peer="fd7a:115c:a1e0::1")
        self._assert_safety_before_drops(rules)
        self.assertIn("ip6 daddr fd7a:115c:a1e0::1 drop", rules)
        self.assertIn("ip6 saddr fd7a:115c:a1e0::1 drop", rules)

    def test_clear_only_touches_orbist_test_table(self) -> None:
        rules = lib.build_nft_rules("clear")
        self.assertEqual(rules.strip(), f"delete table inet {lib.NFT_TABLE}")
        self.assertNotIn("flush ruleset", rules)

    def test_container_netfault_script_ttl_interpolation_and_clear_verify(self) -> None:
        mod = load_script_module("netfault")
        scripts: list[str] = []

        def fake_root_script(host: str, script: str, timeout: int = 60):
            scripts.append(script)
            return {
                "exit_code": 0,
                "stdout": "systemd-run:orbist-test-netfault-c3:120s\n" if "clear" not in script.splitlines()[0] else "cleared\n",
                "stderr": "",
            }

        with (
            mock.patch.object(lib, "check_sudo", return_value=(True, "")),
            mock.patch.object(lib, "ssh_run_root_script", side_effect=fake_root_script),
        ):
            apply_res = mod._apply_container_fault("c3", "block-direct", None, 120)
            clear_res = mod._apply_container_fault("c3", "clear", None, 600)

        self.assertTrue(apply_res["ok"])
        self.assertEqual(apply_res["ttl"], 120)
        self.assertIsNone(apply_res["verified_clean"])
        self.assertIn('ROLLBACK="systemd-run:${UNIT}:120s"', scripts[0])
        self.assertNotIn("${ttl}", scripts[0])
        self.assertIn('--on-active="120s"', scripts[0])
        # Verify bash syntax of generated container fault script
        syntax = subprocess.run(["bash", "-n"], input=scripts[0], text=True, capture_output=True, check=False)
        self.assertEqual(syntax.returncode, 0, msg=syntax.stderr)

        self.assertTrue(clear_res["ok"])
        self.assertTrue(clear_res["verified_clean"])
        self.assertIn(f"nft list table inet {lib.NFT_TABLE}", scripts[1])
        self.assertIn("tc qdisc show dev eth0", scripts[1])
        syntax_clear = subprocess.run(["bash", "-n"], input=scripts[1], text=True, capture_output=True, check=False)
        self.assertEqual(syntax_clear.returncode, 0, msg=syntax_clear.stderr)

    def test_real_netfault_clear_verifies_residue(self) -> None:
        mod = load_script_module("netfault")
        scripts: list[str] = []

        def fake_root_script(host: str, script: str, timeout: int = 60):
            scripts.append(script)
            if script.startswith("id -u "):
                return {"exit_code": 0, "stdout": "1005\n", "stderr": ""}
            return {"exit_code": 0, "stdout": "cleared\n", "stderr": ""}

        with (
            mock.patch.object(lib, "check_sudo", return_value=(True, "")),
            mock.patch.object(lib, "ssh_run_root_script", side_effect=fake_root_script),
        ):
            clear_res = mod._apply_real_fault("tophost", "clear", None, 600)

        self.assertTrue(clear_res["ok"])
        self.assertTrue(clear_res["verified_clean"])
        self.assertIn(f"nft list table inet {lib.NFT_TABLE}", scripts[1])
        self.assertIn('tc qdisc show dev "$IFACE"', scripts[1])
        syntax = subprocess.run(["bash", "-n"], input=scripts[1], text=True, capture_output=True, check=False)
        self.assertEqual(syntax.returncode, 0, msg=syntax.stderr)


class TestRedaction(unittest.TestCase):
    def test_redacts_canaries_and_tokens(self) -> None:
        sample = "\n".join(
            [
                "normal log line: connected to peer c2",
                "canary leaked: ORBIST-CANARY-99887766",
                "tskey=tskey-auth-k1234567890abcdef-XYZ987654321",
                "gh=ghp_1234567890abcdefghijklmnopqrstuvwxyz",
                "pat=github_pat_11ABCDEFGH0123456789_xyz",
                "anthropic=sk-ant-api03-abcdef1234567890abcdef",
                "Authorization: Bearer eyJhbGciOiJIUzI1NiJ9.payload.sig",
                '{"refresh_token": "supersecretvalue12345", "ok": true}',
                "-----BEGIN OPENSSH PRIVATE KEY-----\nAAAAB3NzaC1yc2E\n-----END OPENSSH PRIVATE KEY-----",
            ]
        )
        redacted, count = lib.redact_text(sample, canaries=["ORBIST-CANARY-99887766"])
        self.assertGreaterEqual(count, 8)
        self.assertIn("normal log line: connected to peer c2", redacted)
        for secret in (
            "ORBIST-CANARY-99887766",
            "tskey-auth-k1234567890abcdef-XYZ987654321",
            "ghp_1234567890abcdefghijklmnopqrstuvwxyz",
            "github_pat_11ABCDEFGH0123456789_xyz",
            "sk-ant-api03-abcdef1234567890abcdef",
            "eyJhbGciOiJIUzI1NiJ9.payload.sig",
            "supersecretvalue12345",
            "AAAAB3NzaC1yc2E",
        ):
            self.assertNotIn(secret, redacted)


class TestEndToEndLocalJsonShapes(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory()
        self.state = Path(self._tmp.name) / "state"
        self.env = dict(os.environ)
        self.env["ORBIST_MDT_STATE_DIR"] = str(self.state)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def _run(self, script: str, *args: str) -> tuple[int, dict]:
        proc = subprocess.run(
            [str(HOSTS_DIR / script), *args],
            capture_output=True,
            text=True,
            env=self.env,
            timeout=30,
        )
        data = json.loads(proc.stdout)
        return proc.returncode, data

    def test_exec_thinkbook_success_and_failure(self) -> None:
        rc, data = self._run("exec", "thinkbook", "--", "sh", "-c", "printf hello && echo $HOME")
        self.assertEqual(rc, 0)
        self.assertTrue(data["ok"])
        self.assertEqual(data["host"], "thinkbook")
        self.assertEqual(data["exit_code"], 0)
        self.assertFalse(data["timed_out"])
        self.assertIn("hello", data["stdout"])
        home = Path(data["stdout"].removeprefix("hello").strip())
        self.assertEqual(home.resolve(), (self.state / "thinkbook-home").resolve())
        if home.is_symlink():
            self.addCleanup(home.unlink)

        rc2, data2 = self._run("exec", "thinkbook", "--", "sh", "-c", "echo oops >&2; exit 7")
        self.assertEqual(rc2, 7)
        self.assertFalse(data2["ok"])
        self.assertEqual(data2["exit_code"], 7)
        self.assertIn("oops", data2["stderr"])

    def test_netfault_dry_run_json_shape(self) -> None:
        rc, data = self._run("netfault", "tophost", "block-direct", "--ttl", "120", "--dry-run")
        self.assertEqual(rc, 0)
        self.assertTrue(data["ok"])
        self.assertTrue(data["dry_run"])
        self.assertEqual(data["ttl"], 120)
        self.assertIn("tcp dport 22 accept", data["nft_rules"])
        self.assertIn("udp dport 41641 accept", data["nft_rules"])

    def test_reset_thinkbook_writes_fingerprint(self) -> None:
        rc, data = self._run("reset", "real", "--host", "thinkbook")
        self.assertEqual(rc, 0)
        self.assertTrue(data["ok"])
        self.assertTrue(data["residue_free"])
        self.assertEqual(len(data["fingerprints"]), 1)
        fp = data["fingerprints"][0]
        self.assertEqual(fp["host"], "thinkbook")
        self.assertTrue(Path(fp["fingerprint_path"]).is_file())

    def test_serve_release_and_install_roundtrip_offline(self) -> None:
        # Build a fake target checkout containing a stub binary and real install.sh
        fake_repo = Path(self._tmp.name) / "fake-checkout"
        rel_dir = fake_repo / "target" / "release"
        rel_dir.mkdir(parents=True)
        fake_bin = rel_dir / "orbist"
        fake_bin.write_text("#!/bin/sh\necho orbist-stub-ok\n", encoding="utf-8")
        fake_bin.chmod(0o755)

        install_src = Path("/home/dat/orca/workspaces/orbist/build-everything/packaging/install/install.sh")
        if not install_src.is_file():
            install_src = lib.repo_root() / "packaging" / "install" / "install.sh"
        if install_src.is_file():
            dst_inst = fake_repo / "packaging" / "install" / "install.sh"
            dst_inst.parent.mkdir(parents=True)
            dst_inst.write_text(install_src.read_text(encoding="utf-8"), encoding="utf-8")

        rc, serve_data = self._run("serve-release", str(fake_repo), "--no-serve")
        self.assertEqual(rc, 0)
        self.assertTrue(serve_data["ok"])
        self.assertTrue(serve_data["manifest_url"].endswith("/update-manifest.json"))
        self.assertEqual(len(serve_data["artifacts"]), 1)
        self.assertEqual(len(serve_data["artifacts"][0]["sha256"]), 64)

        # Install into isolated thinkbook-home using real install.sh via file:// manifest
        if install_src.is_file():
            rc_i, inst_data = self._run("install", "thinkbook", serve_data["manifest_url"])
            self.assertEqual(rc_i, 0, msg=f"install failed: {inst_data}")
            self.assertTrue(inst_data["ok"])
            self.assertEqual(inst_data["mode"], "manifest")
            self.assertEqual(inst_data["install_kind"], "desktop")
            rc_e, exec_data = self._run("exec", "thinkbook", "--", "orbist")
            self.assertEqual(rc_e, 0)
            self.assertEqual(exec_data["stdout"].strip(), "orbist-stub-ok")

    def test_serve_release_packages_both_desktop_and_headless_with_package_py(self) -> None:
        fake_repo = Path(self._tmp.name) / "fake-dual"
        rel_dir = fake_repo / "target" / "release"
        rel_dir.mkdir(parents=True)
        (rel_dir / "orbist").write_text("#!/bin/sh\necho desktop-bin\n", encoding="utf-8")
        (rel_dir / "orbist").chmod(0o755)
        (rel_dir / "orbist-headless").write_text("#!/bin/sh\necho headless-bin\n", encoding="utf-8")
        (rel_dir / "orbist-headless").chmod(0o755)

        pkg_src = lib.repo_root() / "scripts" / "package.py"
        if pkg_src.is_file():
            dst_pkg = fake_repo / "scripts" / "package.py"
            dst_pkg.parent.mkdir(parents=True, exist_ok=True)
            dst_pkg.write_text(pkg_src.read_text(encoding="utf-8"), encoding="utf-8")

        install_src = lib.repo_root() / "packaging" / "install" / "install.sh"
        if install_src.is_file():
            dst_inst = fake_repo / "packaging" / "install" / "install.sh"
            dst_inst.parent.mkdir(parents=True, exist_ok=True)
            dst_inst.write_text(install_src.read_text(encoding="utf-8"), encoding="utf-8")

        rc, serve_data = self._run("serve-release", str(fake_repo), "--no-serve")
        self.assertEqual(rc, 0, msg=serve_data)
        self.assertTrue(serve_data["ok"])
        by_kind = {a["kind"]: a for a in serve_data["artifacts"]}
        self.assertEqual(set(by_kind.keys()), {"desktop", "headless"})
        self.assertTrue(by_kind["desktop"]["url"].endswith(".tar.gz"))
        self.assertFalse(by_kind["desktop"]["url"].endswith("-headless.tar.gz"))
        self.assertTrue(by_kind["headless"]["url"].endswith("-headless.tar.gz"))
        self.assertNotEqual(by_kind["desktop"]["sha256"], by_kind["headless"]["sha256"])

        manifest_path = Path(serve_data["serve_dir"]) / "update-manifest.json"
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        self.assertEqual({a["kind"] for a in manifest["artifacts"]}, {"desktop", "headless"})

        self.assertEqual(
            manifest_path.with_suffix(".txt").read_text().splitlines(),
            [f"orbist-manifest 1 {manifest['channel']} {manifest['version']}"]
            + [" ".join(a[k] for k in ("os", "arch", "kind", "sha256", "url")) for a in manifest["artifacts"]],
        )

        # Verify install.sh selects desktop without --headless and headless with --headless
        if install_src.is_file() and "--headless" in install_src.read_text(encoding="utf-8"):
            rc_d, inst_d = self._run("install", "thinkbook", serve_data["manifest_url"])
            self.assertEqual(rc_d, 0, msg=inst_d)
            self.assertEqual(inst_d["install_kind"], "desktop")
            rc_ed, exec_d = self._run("exec", "thinkbook", "--", "orbist")
            self.assertEqual(rc_ed, 0)
            self.assertEqual(exec_d["stdout"].strip(), "desktop-bin")

            rc_h, inst_h = self._run("install", "thinkbook", serve_data["manifest_url"], "--headless")
            self.assertEqual(rc_h, 0, msg=inst_h)
            self.assertEqual(inst_h["install_kind"], "headless")
            rc_eh, exec_h = self._run("exec", "thinkbook", "--", "orbist")
            self.assertEqual(rc_eh, 0)
            self.assertEqual(exec_h["stdout"].strip(), "headless-bin")

    def test_collect_logs_thinkbook_redacts(self) -> None:
        log_dir = self.state / "thinkbook-home" / ".local" / "state" / "orbist"
        log_dir.mkdir(parents=True)
        (log_dir / "node.log").write_text(
            "started ok\nleaked=SECRET_CANARY_42\ntoken=ghp_1234567890abcdefghijklmnopqrstuvwxyz\n",
            encoding="utf-8",
        )
        out_dir = Path(self._tmp.name) / "collected"
        rc, data = self._run("collect-logs", "thinkbook", str(out_dir), "--canary", "SECRET_CANARY_42")
        self.assertEqual(rc, 0)
        self.assertTrue(data["ok"])
        self.assertGreaterEqual(data["redactions"], 2)
        collected_file = out_dir / "state" / ".local" / "state" / "orbist" / "node.log"
        content = collected_file.read_text(encoding="utf-8")
        self.assertNotIn("SECRET_CANARY_42", content)
        self.assertNotIn("ghp_1234567890abcdefghijklmnopqrstuvwxyz", content)
        self.assertIn("started ok", content)

    def test_phone_helpers(self) -> None:
        mod = load_script_module("phone")
        self.assertEqual(mod.escape_adb_text("hello world"), "hello%sworld")
        self.assertTrue(mod._is_offline_error("unable to connect to 100.91.255.106:5555", ""))
        self.assertFalse(mod._is_offline_error("connected to 100.91.255.106:5555", ""))


class TestSshAndSudoHelpers(unittest.TestCase):
    def test_ssh_target_defaults_and_env_overrides(self) -> None:
        from unittest import mock

        with mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("MDT_TOPHOST_SSH", None)
            os.environ.pop("MDT_DATHOME_SSH", None)
            with mock.patch.object(lib, "load_env_var", return_value=None):
                self.assertEqual(lib.ssh_target("tophost"), "agent@dat-1")
                self.assertEqual(lib.ssh_target("dat-home"), "dat-home")
                self.assertEqual(lib.ssh_user("tophost"), "agent")

        with mock.patch.dict(
            os.environ,
            {"MDT_TOPHOST_SSH": "ops@dat-1.ts.net", "MDT_DATHOME_SSH": "alice@dat-home"},
            clear=False,
        ):
            self.assertEqual(lib.ssh_target("tophost"), "ops@dat-1.ts.net")
            self.assertEqual(lib.ssh_user("tophost"), "ops")
            self.assertEqual(lib.ssh_target("dat-home"), "alice@dat-home")
            self.assertEqual(lib.ssh_user("dat-home"), "alice")

    def test_ssh_target_reads_dotenv_file(self) -> None:
        from unittest import mock

        with tempfile.TemporaryDirectory() as tmp:
            env_file = Path(tmp) / ".env"
            env_file.write_text(
                'MDT_TOPHOST_SSH="builder@dat-1"\nexport MDT_DATHOME_SSH=bob@dat-home\n',
                encoding="utf-8",
            )
            with mock.patch.dict(os.environ, {}, clear=False):
                os.environ.pop("MDT_TOPHOST_SSH", None)
                os.environ.pop("MDT_DATHOME_SSH", None)
                self.assertEqual(
                    lib.ssh_target("tophost", extra_env_paths=[env_file]),
                    "builder@dat-1",
                )
                self.assertEqual(
                    lib.ssh_target("dat-home", extra_env_paths=[env_file]),
                    "bob@dat-home",
                )

    def test_ssh_run_root_script_uses_sudo_for_all_remote_hosts(self) -> None:
        from unittest import mock

        captured: list[list[str]] = []

        def fake_run_cmd(argv, **kwargs):
            captured.append(list(argv))
            return {"exit_code": 0, "stdout": "", "stderr": "", "timed_out": False, "duration_ms": 1}

        with mock.patch.dict(
            os.environ,
            {"MDT_TOPHOST_SSH": "agent@dat-1", "MDT_DATHOME_SSH": "dat-home"},
            clear=False,
        ):
            with mock.patch.object(lib, "run_cmd", side_effect=fake_run_cmd):
                lib.ssh_run_root_script("tophost", "id")
                lib.ssh_run_root_script("dat-home", "id")

        self.assertEqual(captured[0][-2:], ["agent@dat-1", "sudo -n bash -s"])
        self.assertEqual(captured[1][-2:], ["dat-home", "sudo -n bash -s"])

    def test_check_sudo_and_publickey_auth_failure(self) -> None:
        from unittest import mock

        with mock.patch.dict(os.environ, {"MDT_TOPHOST_SSH": "agent@dat-1"}, clear=False):
            with mock.patch.object(
                lib,
                "ssh_run",
                return_value={"exit_code": 0, "stdout": "", "stderr": "", "timed_out": False, "duration_ms": 1},
            ):
                ok, err = lib.check_sudo("tophost")
                self.assertTrue(ok)
                self.assertEqual(err, "")

            with mock.patch.object(
                lib,
                "ssh_run",
                return_value={
                    "exit_code": 1,
                    "stdout": "",
                    "stderr": "sudo: a password is required",
                    "timed_out": False,
                    "duration_ms": 1,
                },
            ):
                ok, err = lib.check_sudo("tophost")
                self.assertFalse(ok)
                self.assertIn("agent ALL=(ALL) NOPASSWD: ALL", err)
                self.assertIn("/etc/sudoers.d/agent-nopasswd", err)
                self.assertIn("ssh agent@dat-1", err)

            with mock.patch.object(
                lib,
                "ssh_run",
                return_value={
                    "exit_code": 255,
                    "stdout": "",
                    "stderr": "agent@dat-1: Permission denied (publickey).",
                    "timed_out": False,
                    "duration_ms": 1,
                },
            ):
                ok, err = lib.check_sudo("tophost")
                self.assertFalse(ok)
                self.assertIn("Authorize ~/.ssh/", err)
                self.assertIn("for agent on tophost", err)
                self.assertIn("agent@dat-1", err)

    def test_exec_build_argv_uses_sudo_and_tailscale_target(self) -> None:
        from unittest import mock

        mod = load_script_module("exec")
        with mock.patch.dict(os.environ, {"MDT_TOPHOST_SSH": "agent@dat-1"}, clear=False):
            argv_top, _ = mod.build_exec_argv("tophost", ["id", "-u"])
            self.assertEqual(argv_top[-2], "agent@dat-1")
            self.assertIn("sudo -n -u orbist-test", argv_top[-1])
            self.assertNotIn("runuser", argv_top[-1])

            argv_c1, _ = mod.build_exec_argv("c1", ["id", "-u"])
            self.assertEqual(argv_c1[-2], "agent@dat-1")
            self.assertTrue(argv_c1[-1].startswith("sudo -n docker exec "))
            self.assertIn("PATH=/home/orbist-test/.local/bin:", argv_c1[-1])
            self.assertIn('bash -lc \'export PATH="$HOME/.local/bin:$PATH"', argv_top[-1])

    def test_strip_sudo_host_warning_in_lib_paths(self) -> None:
        warn = "sudo: unable to resolve host dat-1: Name or service not known"
        other_sudo = "sudo: unable to resolve host dat-1: Temporary failure in name resolution"

        # Direct helper strips only the benign warning line
        self.assertEqual(
            lib.strip_sudo_host_warning(f"{warn}\nreal error\n{other_sudo}\n"),
            f"real error\n{other_sudo}\n",
        )
        self.assertEqual(lib.strip_sudo_host_warning(warn), "")

        # run_cmd strips warning from stderr on normal return (used by exec/install/netfault/reset/init/collect-logs)
        fake_proc = mock.Mock(returncode=1, stdout=warn, stderr=f"{warn}\npermission denied\n")
        with mock.patch.object(subprocess, "run", return_value=fake_proc):
            res = lib.run_cmd(["ssh", "dat-1", "sudo", "-n", "id"])
        self.assertEqual(res["stderr"], "permission denied\n")
        self.assertEqual(res["stdout"], warn)

        # run_cmd strips warning on TimeoutExpired and falls back when nothing else remains
        timeout_exc = subprocess.TimeoutExpired(cmd=["ssh"], timeout=5, output=b"", stderr=f"{warn}\n".encode())
        with mock.patch.object(subprocess, "run", side_effect=timeout_exc):
            res_to = lib.run_cmd(["ssh", "dat-1", "sleep", "10"], timeout=5)
        self.assertTrue(res_to["timed_out"])
        self.assertEqual(res_to["stderr"], "Command timed out after 5s")

        # check_sudo strips warning from failure detail
        with mock.patch.dict(os.environ, {"MDT_TOPHOST_SSH": "agent@dat-1"}, clear=False):
            with mock.patch.object(
                lib,
                "ssh_run",
                return_value={
                    "exit_code": 1,
                    "stdout": "",
                    "stderr": f"{warn}\nsudo: a password is required\n",
                    "timed_out": False,
                    "duration_ms": 1,
                },
            ):
                ok, err = lib.check_sudo("tophost")
        self.assertFalse(ok)
        self.assertNotIn("unable to resolve host", err)
        self.assertIn("sudo: a password is required", err)

        # fail_json strips warning from error and extra stderr
        with mock.patch.object(lib, "emit_json") as emit, mock.patch.object(lib, "log"):
            with self.assertRaises(SystemExit):
                lib.fail_json(f"{warn}\nboom", extra={"stderr": f"{warn}\ndetail"})
        emit.assert_called_once_with({"ok": False, "error": "boom", "stderr": "detail"})


if __name__ == "__main__":
    unittest.main()
