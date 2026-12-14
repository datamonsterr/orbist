#!/usr/bin/env python3
"""Inventory the pinned Infinitary docs and published protocol without copying content."""

import argparse
from collections import defaultdict
import json
from pathlib import Path
import re
import subprocess
from textwrap import wrap


BASELINE = "9a264649d50f83aa83a28be23c86149672cfe161"
ORIGIN = "https://github.com/datamonsterr/infinitary-apps"
DESTINATION = Path(__file__).with_name("infinitary-coverage.md")
CHANGES = "src/shared/contract-changes"

# IDs are acceptance cases in product.md. R01/R02 pages are legacy repo references.
# Mixed pages retain their inherited acceptance case as well.
PAGES = {
    "I01": """
        orchestrator-contract firstmate-runaway-hardening task-capture report-sort inbox
        review-handoffs sequences programs runbooks lessons task-tags task-graph
    """,
    "I01 I08": "from-firstmate task-record task-retention",
    "I02": """
        card-authoring card-threads card-evidence task-board task-card-tabs project-focus
        renderer crew-orbits composer keyboard card-overlay first-launch translucent-window
        fonts themes ambient-music i18n vocabulary
    """,
    "I03": """
        routing kind-classifier decision-models subscriptions-tab usage quota model-lists
        custom-api claude-client claude-model-probe claude-renew-probe antigravity-client
        codex-client
    """,
    "I04": "automation project-files fleet forge outside-intake required-actions",
    "I05": """
        knowledge personal-resources integrations tool-repetition axi-commands task-browser
        files leftover-programs fseventsd heavy-runs ui-plugins personal-panels web-search
        image-generation
    """,
    "I05 I06": "live-prototype-security",
    "I06": """
        secrets macos-privacy usage-report audit-stream harness-policies managed-policy
        hooks action-gate phone-push sharing feedback google-verification
    """,
    "I07": "devices view helper run ios android",
    "I07 I08": "connection",
    "I08": """
        contract infinitary-rename saved-data-compatibility reset release-notes alpha
        mac-installation windows windows-private-files linux-packages
    """,
    "I08 R02": "local-code-signing android-build",
    "I09": """
        task-tags-eval freeze-recorder account-evaluation replay-harness dev-observe
        provenance-capture corpus-export miss-deriver dispatch-extractor
        supervision-extractor duplicate-deriver local-orchestrator
    """,
    "R01": "principles",
    "I01 I07 I08 R01": "architecture",
    "I04 R02": "delivery-rigor public-ci",
    "R02": "agents-reach testing test-cohorts e2e-contracts windows-feasibility docs-site",
}

FAMILIES = {
    "I01": "conversation converse crew decisions runbooks",
    "I01 I02 I08": "tasks task",
    "I02": "cards feed own-window pictures presence voice window",
    "I01 I02 I03": "app",
    "I03": "accounts auth models quota spent-starts usage",
    "I04": "automation batches forges projects repos",
    "I05": "browser knowledge plugins shell",
    "I05 I06": "integrations",
    "I06": "claude-policy local-yes policy secrets sharing",
    "I07": "computers devices home-move standby view",
    "I08": "home-reset home-update release-notes retention update",
    "I09": "observe sql",
    "I01 I02 I03 I04 I05 I06 I09": "settings",
    "I01 I02 I03 I04 I05 I06 I07": "event work",
}

ORDERS = {
    "orders": "I01 I04 I05 I07",
    "signInOrders": "I03 I04 I06 I07",
    "browserOrders": "I05 I06",
    "fileOrders": "I05 I06",
    "homeMoveOrders": "I06 I07",
    "tailscaleOrders": "I06 I07",
    "standbyOrders": "I06 I07",
    "standbyPeersOrders": "I06 I07",
    "copyLink": "I05 I06 I07",
    "terminalStepOrders": "I05 I06 I07",
    "resourceOrders": "I05 I07",
    "updateOrders": "I07 I08",
    "downloadOrders": "I07 I08",
    "restartOrders": "I07 I08",
    "sourceOrders": "I07 I08",
    "packageCopyOrders": "I07 I08",
    "packageOrders": "I07 I08",
}


def mapping(groups, suffix=""):
    result = {}
    for cases, members in groups.items():
        for member in members.split():
            key = member + suffix
            if key in result:
                raise ValueError(f"Duplicate coverage mapping for {key}")
            result[key] = cases
    return result


def require_same(label, expected, actual):
    missing = set(expected) - set(actual)
    extra = set(actual) - set(expected)
    if missing or extra:
        raise ValueError(f"{label}: missing {sorted(missing)}, extra {sorted(extra)}")


def acceptance_links(cases):
    return " ".join(f"[{case}](product.md#{case.lower()})" for case in cases.split())


def source_link(path, kind="blob", label=None):
    return f"[`{label or path}`]({ORIGIN}/{kind}/{BASELINE}/{path})"


def generate(source):
    def git(*args):
        return subprocess.check_output(["git", "-C", str(source), *args], text=True)

    def read(path):
        return git("show", f"{BASELINE}:{path}")

    docs = defaultdict(list)
    section = None
    for line in read("docs/README.md").splitlines():
        if line.startswith("## "):
            section = line.removeprefix("## ")
        match = re.match(r"- `([^ `]+\.md)`:", line)
        if match:
            if section is None:
                raise ValueError(f"Missing index section for {line}")
            docs[section].append(match[1])
    indexed = [page for pages in docs.values() for page in pages]
    if len(indexed) != len(set(indexed)):
        raise ValueError("Duplicate source index page")
    tracked = git("ls-tree", "--name-only", f"{BASELINE}:docs").splitlines()
    require_same("Markdown docs", [name for name in tracked if name.endswith(".md") and name != "README.md"], indexed)
    page_cases = mapping(PAGES, ".md")
    require_same("Page coverage", indexed, page_cases)

    contract = json.loads(read("docs/contract.json"))
    top = {"title", "generated", "jsonSchemaDialect", "protocolVersion", "versionRule",
           "capabilities", "connection", "requests", "pushes"}
    require_same("Contract sections", top | ORDERS.keys(), contract)
    order_count = sum(len(contract[name]["requests"]) for name in ORDERS)
    family_cases = mapping(FAMILIES)
    contract_families = {name.split(":")[1] for group in ("requests", "pushes") for name in contract[group]}
    require_same("Wire coverage", contract_families, family_cases)
    all_cases = {
        case for cases in (*PAGES, *FAMILIES, *ORDERS.values(), "I07 I08") for case in cases.split()
    }
    product = Path(__file__).with_name("product.md").read_text()
    for case in all_cases:
        if f'<a id="{case.lower()}"></a>' not in product:
            raise ValueError(f"Missing product acceptance anchor {case}")

    changes = sorted(
        name.removesuffix(".md")
        for name in git("ls-tree", "--name-only", f"{BASELINE}:{CHANGES}").splitlines()
        if name.endswith(".md") and name != "README.md"
    )
    lines = [
        "# Pinned Infinitary coverage inventory",
        "",
        "<!-- Generated by generate-infinitary-coverage.py. Edit mappings there. -->",
        "",
        f"Source [Infinitary fork at `{BASELINE}`]({ORIGIN}/tree/{BASELINE}).",
        f"Protocol `{contract['protocolVersion']}`, view floor `{contract['versionRule']['viewFloor']}`, "
        f"worker majors behind `{contract['versionRule']['majorsBehind']}`.",
        f"Inventory includes {len(indexed)} indexed docs, {len(contract['requests'])} requests, "
        f"{len(contract['pushes'])} pushes, {order_count} orders and {len(changes)} contract-change records.",
        "",
        "Generate from a checkout containing the pinned commit with "
        "`python3 docs/generate-infinitary-coverage.py --source PATH`.",
        "Add `--check` to compare without writing.",
        "Every source row uses the pinned Git objects.",
        "",
        "I-links identify inherited acceptance cases. R-links mark legacy repo reference or mixed reference pages.",
        "Follow the indexed pages for UI-only behavior. The published schemas define the full wire shapes. "
        + source_link("docs/contract.json"),
        "The published contract excludes desktop-host channels. The UI pages cover their user-visible behavior.",
        "Preserve each source's feature and platform conditions, including development-only tools and existing phone coverage levels.",
        "",
        "## Indexed documentation",
        "",
        "Each row links directly to the page at the pinned revision. " + source_link("docs/README.md"),
    ]
    for section, pages in docs.items():
        lines.extend(["", f"### {section}", "", "| Source page | Acceptance |", "| --- | --- |"])
        lines.extend(
            f"| {source_link(f'docs/{page}', label=page)} | {acceptance_links(page_cases[page])} |"
            for page in pages
        )

    lines.extend([
        "", "## Connection and compatibility", "",
        f"Handshake, compatibility and persisted trust use {acceptance_links('I07 I08')}.",
        "The full pin retains frame variants, pairing and fetch schemas, limits, statuses and result shapes.",
        "",
        "- Connection shapes: " + ", ".join(f"`connection.{key}`" for key in sorted(contract["connection"])),
        "- Version rules: " + ", ".join(f"`versionRule.{key}`" for key in sorted(contract["versionRule"])),
        "- Capabilities: " + ", ".join(f"`{name}`" for name in sorted(contract["capabilities"])),
        "",
        "## Core requests and pushes",
        "",
        "Read effect, client reach and acceptance together. Confirm refused operations through the same wire entry point.",
        "",
        "| Shape | Name | Effect | Reach | Acceptance |",
        "| --- | --- | --- | --- | --- |",
    ])
    for group, kind in (("requests", "Request"), ("pushes", "Push")):
        for name, shape in sorted(contract[group].items()):
            effect = shape["effect"] if kind == "Request" else "—"
            reach = shape["reach"] if kind == "Request" else "—"
            cases = acceptance_links(family_cases[name.split(":")[1]])
            lines.append(f"| {kind} | `{name}` | {effect} | {reach} | {cases} |")

    lines.extend([
        "", "## Orders", "",
        "The pinned section defines each order's schemas and version gates. Copy-link orders use their own transport.",
        "",
        "| Section | Name | Effect | Acceptance |", "| --- | --- | --- | --- |",
    ])
    for section, cases in ORDERS.items():
        for name, shape in sorted(contract[section]["requests"].items()):
            lines.append(f"| `{section}` | `{name}` | {shape['effect']} | {acceptance_links(cases)} |")

    lines.extend([
        "", "## Advertised change records", "",
        f"Each name corresponds to a Markdown record at the pin. {source_link(CHANGES, kind='tree')}",
        f"Use these records for the feature gates in {acceptance_links('I08')}. The major record supplies the view-floor rule.",
        "",
    ])
    lines.extend(wrap(" ".join(f"`{name}`" for name in changes), width=100, break_long_words=False, break_on_hyphens=False))
    return "\n".join(lines) + "\n"


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, required=True, help="Path to a checkout containing the pin")
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    try:
        generated = generate(args.source.expanduser())
        if args.check:
            if DESTINATION.read_text() != generated:
                parser.exit(1, f"Stale inventory: regenerate {DESTINATION.name}\n")
        else:
            DESTINATION.write_text(generated)
    except (OSError, subprocess.CalledProcessError, ValueError) as error:
        parser.exit(1, f"{error}\n")


if __name__ == "__main__":
    main()
