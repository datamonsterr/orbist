"""Select CI test binaries before compilation and verify the inventory in gates."""

import json
import subprocess
import sys
from collections import Counter

PLATFORM = {"orbist-engine", "orbist-headless", "orbist-fleet", "orbist-net", "orbist-protocol", "orbist-store"}

# Whole-package suites use Cargo defaults. Split packages select only the listed targets.
SUITES = {
    "engine": {
        "orbist-engine": """
            lib:orbist_engine debug_trace desktop_api desktop_fleet i01_delegation i03_accounts
            i03_system1 i04_delivery i05_tools i06_adapters i06_consent i06_custody i06_gate
            i06_personal_cloud i06_system1 i08_compatibility i09_diagnostics n02_retirement n03_accounts
            n03_configuration n03_isolation n03_native n03_native_runtime n03_personal_cloud n03_shared
            n03_system1 n04_context n06_approvals n06_periodic n06_recovery n06_units n07_routing
            n07_system1 n07_transport n08_fleet_peers n08_release_host n10_personal_cloud
            n11_host_inventory n11_personal_cloud n12_host_health n12_personal_cloud platform_drills
            r01_drivers r01_reuse sealed
        """,
    },
    "fleet": {
        "orbist-fleet": """
            lib:orbist_fleet connectivity home_move i05_tools i07_device_control ledger model
            model_delivery n02_enrollment n03_configuration n05_election n05_failover n05_personal_cloud
            n05_project_move n06_pack_handoff n06_recovery provider_orders restart
        """,
        "orbist-net": """
            lib:orbist_net backends i07_devices keyed memory n02_enrollment relay_race tailscale
        """,
        "orbist-protocol": """
            lib:orbist_protocol cloud_wire i08_compatibility personal_cloud reconnect_vectors wire
        """,
        "orbist-store": """
            lib:orbist_store i01_delegation i03_accounts i04_delivery i08_compatibility i09_diagnostics
            n01_desktop n04_context store
        """,
    },
    "headless-unit": {
        "orbist-headless": "lib:orbist_headless bin:orbist-headless",
    },
    "headless-enrollment": {
        "orbist-headless": """
            enrollment fleet_status inherited_home n02_enrollment n02_personal_cloud remote
        """,
    },
    "headless-service": {
        "orbist-headless": """
            debug_trace i06_system1 local_api mcp n03_personal_cloud n03_system1 n06_recovery
            n07_system1 n10_production_cloud phone proxy_isolation rollout settings_api update
        """,
    },
    "desktop-unit": {
        "orbist-desktop": "lib:orbist_desktop bin:orbist",
    },
    "desktop-1": {
        "orbist-desktop": """
            brand i02_appearance i02_cues i02_panels i03_system1 i06_consent i09_diagnostics live_run
            n02_enrollment n03_system1 n06_recovery n07_routing n10_personal_cloud r01_reuse shell
            view_model
        """,
    },
    "desktop-2": {
        "orbist-desktop": """
            headless_flag i02_brand i02_language i02_tray i04_delivery i07_devices live n01_desktop
            n02_fleet n04_context n06_service_loss n07_system1 n12_personal_cloud session theme
            visual_states
        """,
    },
    "desktop-3": {
        "orbist-desktop": """
            i01_delegation i02_cards i02_locales i03_accounts i05_tools i08_compatibility live_cloud
            n01_remote n03_configuration n05_failover n06_window n09_personal_cloud packaged
            settings_boards verdict_fixes
        """,
    },
    "sim": {
        "orbist-sim": """
            lib:orbist_sim i01_delegation i02_cards i03_accounts i03_system1 i04_delivery i05_tools
            i06_consent i06_personal_cloud i06_system1 i07_devices i07_personal_cloud i08_compatibility
            i09_diagnostics n01_desktop n02_enrollment n02_pairing n02_personal_cloud n03_accounts
            n03_configuration n03_personal_cloud n03_service n03_system1 n04_context n05_failover
            n05_personal_cloud n06_personal_cloud n06_recovery n06_service n07_accounts n07_proxy
            n07_routing n07_system1 n08_updates n09_personal_cloud n10_personal_cloud n11_personal_cloud
            n12_personal_cloud r01_reuse r01_system1 r02_gates
        """,
    },
    "remaining": {
        "orbist-cloud": """
            lib:orbist_cloud live_adapters n02_relay n09_adapters n09_docker n09_hosted
            n09_personal_cloud n10_oidc n10_personal_cloud
        """,
        "orbist-domain": """
            lib:orbist_domain i01_delegation n05_failover split_task_key_oracle_replay
        """,
        "orbist-mobile": "lib:orbist_mobile bin:orbist-mobile cli outbox",
        "orbist-policy": "lib:orbist_policy i06_consent n03_configuration n04_context",
        "orbist-remote": "lib:orbist_remote",
        "orbist-routing": """
            lib:orbist_routing i03_accounts n07_accounts n07_routing n12_personal_cloud r01_reuse
        """,
        "orbist-system1": "lib:orbist_system1 i03_system1 n03_system1 n07_system1",
        "orbist-trace": "lib:orbist_trace events file",
        "xtask": """
            bin:xtask n08_installers n08_mobile n08_pages n08_release r01_reuse r02_gates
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


def command(suite, linux):
    if suite == "docs":
        packages = ["--workspace"] if linux else [arg for p in sorted(PLATFORM) for arg in ("-p", p)]
        return ["cargo", "test", "--locked", "--no-fail-fast", "--doc", *packages]

    args = ["cargo", "nextest", "run", "--locked", "--profile", "ci"]
    for package, targets in SUITES[suite].items():
        args.extend(["-p", package])
        if package in {"orbist-desktop", "orbist-headless"}:
            for target in targets.split():
                if target.startswith("lib:"):
                    args.append("--lib")
                elif target.startswith("bin:"):
                    args.extend(["--bin", target[4:]])
                else:
                    args.extend(["--test", target])
    if linux and "orbist-headless" in SUITES[suite]:
        args.extend(["--features", "testing"])
    if "orbist-cloud" in SUITES[suite]:
        args.extend(["--features", "orbist-cloud/legacy-fixtures"])
    return args


if __name__ == "__main__":
    if sys.argv[1:] in ([], ["--matrix"]):
        metadata = subprocess.check_output(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"])
        check(json.loads(metadata)["packages"])
        if len(sys.argv) == 1:
            sys.exit(0)
        platform = [name for name, suite in SUITES.items() if PLATFORM.intersection(suite)]
        print("linux=" + json.dumps(["docs", *SUITES]))
        print("platform=" + json.dumps(["docs", *platform]))
    else:
        subprocess.run(command(sys.argv[1], sys.platform == "linux"), check=True)
