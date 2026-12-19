"""Select CI test binaries before compilation and verify the inventory before fanout."""

import json
import os
from pathlib import Path
import subprocess
import sys
from collections import Counter

NETWORK = {"orbist-net", "orbist-protocol"}
PLATFORM = {
    "darwin": {
        "core": {"orbist-engine"},
        "fleet": NETWORK | {"orbist-fleet"},
        "app": {"orbist-headless", "orbist-store", "xtask"},
    },
    "win32": {
        "core": NETWORK | {"orbist-engine"},
        "fleet": {"orbist-fleet"},
        "app": {"orbist-headless", "orbist-store", "xtask"},
    },
}

# Whole-package runs still require inventory review for every new binary.
SUITES = {
    "core": {
        "orbist-cloud": """
            lib:orbist_cloud live_adapters n02_relay n09_adapters n09_docker n09_hosted
            n09_personal_cloud n10_oidc n10_personal_cloud
        """,
        "orbist-domain": """
            lib:orbist_domain i01_delegation n05_failover split_task_key_oracle_replay
        """,
        "orbist-engine": """
            lib:orbist_engine debug_trace desktop_api desktop_fleet i01_delegation i03_accounts
            i03_system1 i04_delivery i05_tools i06_adapters i06_consent i06_custody i06_gate
            i06_personal_cloud i06_system1 i08_compatibility i09_diagnostics n02_retirement n03_accounts
            n03_configuration n03_isolation n03_native n03_native_runtime n03_personal_cloud n03_shared
            n03_system1 n04_context n06_approvals n06_periodic n06_recovery n06_units n07_routing run_limits
            n07_system1 n07_transport n08_channels n08_fleet_peers n08_release_host n08_windows_swap n10_personal_cloud
            n11_host_inventory n11_personal_cloud n12_host_health n12_personal_cloud platform_drills
            r01_drivers r01_reuse sealed
        """,
        "orbist-fleet": """
            lib:orbist_fleet connectivity home_move i05_tools i07_device_control ledger model
            model_delivery n02_enrollment n03_configuration n05_election n05_failover n05_personal_cloud
            n05_project_move n06_pack_handoff n06_recovery provider_orders restart
        """,
        "orbist-mobile": "lib:orbist_mobile bin:orbist-mobile cli journey outbox",
        "orbist-net": """
            lib:orbist_net backends i07_devices keyed memory n02_enrollment relay_race tailscale
        """,
        "orbist-policy": "lib:orbist_policy i06_consent n03_configuration n04_context",
        "orbist-protocol": """
            lib:orbist_protocol cloud_wire i08_compatibility personal_cloud reconnect_vectors wire
        """,
        "orbist-remote": "lib:orbist_remote",
        "orbist-routing": """
            lib:orbist_routing i03_accounts n07_accounts n07_routing n12_personal_cloud r01_reuse
        """,
        "orbist-sim": """
            lib:orbist_sim i01_delegation i02_cards i03_accounts i03_system1 i04_delivery i05_tools
            i06_consent i06_personal_cloud i06_system1 i07_devices i07_personal_cloud i08_compatibility
            i09_diagnostics n01_desktop n02_enrollment n02_pairing n02_personal_cloud n03_accounts
            n03_configuration n03_device_scope n03_personal_cloud n03_service n03_system1 n04_context n05_failover
            n05_personal_cloud n06_personal_cloud n06_recovery n06_service n07_accounts n07_proxy
            n07_routing n07_system1 n08_updates n09_personal_cloud n10_personal_cloud n11_personal_cloud
            n12_personal_cloud n13_proof r01_reuse r01_system1 r02_gates
        """,
        "orbist-store": """
            lib:orbist_store i01_delegation i03_accounts i04_delivery i08_compatibility i09_diagnostics
            n01_desktop n04_context store
        """,
        "orbist-system1": "lib:orbist_system1 i03_system1 n03_system1 n07_system1",
        "orbist-trace": "lib:orbist_trace closed_output events file",
        "xtask": """
            bin:xtask n08_installers n08_mobile n08_pages n08_release r01_reuse r02_gates
        """,
    },
    "app": {
        "orbist-desktop": """
            lib:orbist_desktop bin:orbist brand i02_appearance i02_cues i02_panels i03_system1
            i06_consent i09_diagnostics live_run n02_enrollment n03_system1 n06_recovery n07_routing
            n10_personal_cloud r01_reuse shell view_model headless_flag i02_brand i02_language i02_tray
            i04_delivery i07_devices live live_devices live_heavy n01_desktop n02_fleet n04_context n06_service_loss n07_system1
            n12_personal_cloud session theme visual_states i01_delegation i02_cards i02_locales
            i03_accounts i05_tools i08_compatibility icons live_cloud n01_remote n03_configuration
            n05_failover n06_window n09_personal_cloud packaged settings_boards settings_hierarchy verdict_fixes j12_walk
        """,
        "orbist-headless": """
            lib:orbist_headless bin:orbist-headless context_api enrollment fleet_status inherited_home
            n02_enrollment n02_personal_cloud remote debug_trace i06_system1 local_api mcp
            n03_personal_cloud n03_system1 n06_recovery n07_system1 n10_production_cloud phone
            proxy_isolation rollout settings_api update
        """,
    },
}


def check(packages):
    expected = Counter()
    for package in packages:
        for target in package["targets"]:
            if target["test"]:
                kind = target["kind"][0]
                name = target["name"]
                expected[package["name"], name if kind == "test" else f"{kind}:{name}"] += 1
    assigned = Counter(
        (package, name)
        for suite in SUITES.values()
        for package, targets in suite.items()
        for name in targets.split()
    )
    if expected != assigned:
        raise SystemExit(f"Unassigned tests: {expected - assigned}; stale or duplicate: {assigned - expected}")


def commands(suite, platform, live=None):
    packages = SUITES[suite] if platform == "linux" else PLATFORM[platform][suite]
    selection = [arg for p in sorted(packages) for arg in ("-p", p)]
    if "orbist-cloud" in packages:
        selection.extend(["--features", "orbist-cloud/legacy-fixtures"])

    tests = ["cargo", "nextest", "run", "--locked", "--profile", "ci", *selection]
    if live:
        tests.extend(["-E", live, "--test-threads=1"])
    elif platform != "linux" and "xtask" in packages:
        tests.extend(["-E", "not package(=xtask) | binary(=n08_installers)"])
    # xtask is binary-only. Reuse the identical package and feature selection.
    docs = ["cargo", "test", "--locked", "--no-fail-fast", "--doc", *selection]
    return tests, docs


def changed_files():
    base = os.getenv("CHECK_BASE", "")
    if os.getenv("GITHUB_EVENT_NAME") != "pull_request" or not base or not base.strip("0"):
        return []
    try:
        diff = subprocess.check_output(["git", "diff", "--name-only", "--no-renames", "-z", base, "HEAD", "--"])
    except subprocess.CalledProcessError:
        return []
    return [os.fsdecode(path) for path in diff.split(b"\0") if path]


def affected_packages(metadata, paths):
    packages = metadata["packages"]
    all_names = {p["name"] for p in packages}
    if not paths:
        return all_names
    owners = {
        Path(p["manifest_path"]).parent.relative_to(metadata["workspace_root"]).as_posix(): p["name"]
        for p in packages
    }
    affected = set()
    for path in paths:
        if path in {"README.md", "docs/development.md"}:
            continue
        parts = path.split("/")
        owner = owners.get("/".join(parts[:2]))
        if (len(parts) < 3 or parts[0] != "crates" or not owner
                or {"assets", "fixtures", "Cargo.toml"} & set(parts)):
            return all_names
        affected.add(owner)

    # --no-deps lists declared edges including optional, build, dev and platform dependencies.
    dependents = {name: set() for name in all_names}
    for package in packages:
        for dep in package["dependencies"]:
            if dep["name"] in dependents:
                dependents[dep["name"]].add(package["name"])
    pending = list(affected)
    while pending:
        new = dependents[pending.pop()] - affected
        affected.update(new)
        pending.extend(new)
    return affected


def journeys_required(metadata, paths):
    if not paths:
        return True
    rust = []
    for path in paths:
        parts = path.split("/")
        if {"assets", "fixtures"} & set(parts):
            return True
        # Container preflight reads the acceptance map before running journeys.
        if path.startswith("docs/") and path.endswith(".md") and path != "docs/acceptance.md":
            continue
        if path in {"README.md", "CHANGELOG.md", "scripts/test-ios-phone"}:
            continue
        if path.startswith("ios/Infinitary/") and path.endswith(".swift") and parts[-1] != "Package.swift":
            continue
        if path.startswith(("android/app/src/", "android/kit/src/", "android/benchmark/src/")) and path.endswith(".kt"):
            continue
        if len(parts) < 4 or parts[0] != "crates" or parts[2] not in {"src", "tests"} or not path.endswith(".rs"):
            return True
        rust.append(path)
    return bool(rust and affected_packages(metadata, rust) & {"orbist-desktop", "orbist-headless"})


def selection(metadata, paths):
    affected = affected_packages(metadata, paths)
    suites = [suite for suite, packages in SUITES.items() if affected.intersection(packages)]
    platform = [
        {"os": runner, "suite": suite}
        for system, runner in (("darwin", "macos-15"), ("win32", "windows-2025"))
        for suite, packages in PLATFORM[system].items() if affected & packages
    ]
    return {
        "suites": suites,
        "platform": platform,
        "run_linux": bool(suites),
        "run_platform": bool(platform),
        "run_windows": "orbist-desktop" in affected,
        "run_model": "orbist-fleet" in affected,
        "run_release": bool(affected & {"orbist-desktop", "xtask"}),
        "run_journeys": journeys_required(metadata, paths),
    }


if __name__ == "__main__":
    if sys.argv[1:] in ([], ["--matrix"], ["--scope"]):
        metadata = json.loads(subprocess.check_output(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"]))
        check(metadata["packages"])
        if len(sys.argv) > 1:
            paths = changed_files() if sys.argv[1] == "--scope" else []
            for key, value in selection(metadata, paths).items():
                print(f"{key}={json.dumps(value)}")
    else:
        live = sys.argv[2] if len(sys.argv) == 3 else None
        tests, docs = commands(sys.argv[1], sys.platform, live)
        result = subprocess.run(tests)
        if not live:
            subprocess.run(docs, check=True)
        sys.exit(result.returncode)
