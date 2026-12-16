#!/usr/bin/env python3
"""Render public release surfaces from one validated Orbist ledger."""

import argparse
import json
import re
import sys
from datetime import datetime, timezone
from pathlib import Path
from urllib.parse import urlsplit

ROOT = Path(__file__).resolve().parents[1]
LEDGER = ROOT / "release-notes"
KINDS = {"feature": "Features", "improvement": "Improvements", "fix": "Fixes", "removal": "Removals"}
AREAS = "desktop projects crew routing devices security settings mobile installation releases".split()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def fields(obj, required, optional=()):
    keys = set(required.split())
    require(isinstance(obj, dict) and keys <= obj.keys() <= keys.union(optional),
            f"expected keys {required}, optional {list(optional)}")


def string(value):
    require(isinstance(value, str) and value.strip(), "expected non-empty string")
    return value


def array(value):
    require(isinstance(value, list), "expected array")
    return value


def version(value):
    require(re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+(?:-alpha\.[0-9]+)?", string(value)),
            "expected vX.Y.Z or vX.Y.Z-alpha.N")
    return value


def unique_fields(pairs):
    obj = {}
    for key, value in pairs:
        require(key not in obj, f"duplicate key {key}")
        obj[key] = value
    return obj


def read(path):
    try:
        return json.loads(path.read_text(encoding="utf-8"), object_pairs_hook=unique_fields)
    except ValueError as error:
        raise ValueError(f"{path}: {error}") from error


def ledger():
    entries, pins, seen, published = {}, {}, set(), set()
    for path in sorted((LEDGER / "changes").glob("*.json")):
        record = read(path)
        fields(record, "entries exclusions")
        for group in ("entries", "exclusions"):
            for item in array(record[group]):
                if group == "entries":
                    fields(item, "id kind area title body docsPages", ["highlight"])
                    require(string(item["kind"]) in KINDS, "invalid kind")
                    require(string(item["area"]) in AREAS, "invalid area")
                    string(item["title"])
                    string(item["body"])
                    for page in array(item["docsPages"]):
                        string(page)
                    require(type(item.get("highlight", 0)) is int, "invalid highlight")
                    entries[string(item["id"])] = item
                else:
                    fields(item, "id reason")
                    string(item["reason"])
                key = string(item["id"])
                require(key not in seen, f"duplicate ID {key}")
                seen.add(key)
    require(seen, "empty ledger")
    for path in (LEDGER / "releases").glob("*.json"):
        pin = read(path)
        fields(pin, "version entries")
        tag = version(pin["version"])
        require(path.stem == tag, f"filename must match {tag}")
        ids = array(pin["entries"])
        for key in ids:
            require(string(key) in entries, f"unknown entry {key}")
        require(len(ids) == len(set(ids)), f"duplicate ID in {tag}")
        pins[tag] = [entries[key] for key in ids]
        published.update(ids)
    return pins, [item for key, item in entries.items() if key not in published]


def markdown(tag, items):
    lines = [f"## {tag}", ""]
    for area in sorted({item["area"] for item in items}):
        lines.extend([f"### {area.title()}", ""])
        for kind, label in KINDS.items():
            group = [i for i in items if i["area"] == area and i["kind"] == kind]
            if group:
                lines.extend([f"#### {label}", ""])
                lines.extend(f"- **{i['title']}** — {i['body']}" for i in group)
                lines.append("")
    return "\n".join(lines)


def https(url):
    parts = urlsplit(string(url))
    require(parts.scheme == "https" and parts.hostname, "expected HTTPS URL")
    return url


def manifest(args, items):
    require(args.version == "v0.0.0" or (args.channel == "alpha") == ("-" in args.version),
            "version must match release channel")
    artifacts = array(read(args.artifacts_json)) if args.artifacts_json else []
    seen = set()
    for artifact in artifacts:
        fields(artifact, "os arch url sha256", ("kind",))
        kind = artifact.get("kind", "desktop")
        require(kind in ("desktop", "headless"), "invalid artifact kind")
        target = string(artifact["os"]), string(artifact["arch"]), kind
        require(target[0] in ("macos", "linux", "windows") and target[1] in ("x86_64", "arm64"),
                "invalid artifact target")
        require(target not in seen, "duplicate artifact target")
        seen.add(target)
        https(artifact["url"])
        require(re.fullmatch("[0-9a-f]{64}", string(artifact["sha256"])), "invalid SHA-256")
    ranked = sorted((i for i in items if "highlight" in i), key=lambda i: i["highlight"])
    data = {
        "schemaVersion": 1, "version": args.version, "channel": args.channel,
        "publishedAt": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "minSupportedVersion": "v0.0.0",
        "releaseNotesUrl": https(args.base_url).rstrip("/") + "/docs/whats-new/",
        "highlights": [i["id"] for i in ranked], "changes": items, "artifacts": artifacts,
    }
    if args.sidecar_out:
        rows = [("orbist-manifest", str(data["schemaVersion"]), data["channel"], data["version"])]
        rows.extend((a["os"], a["arch"], a.get("kind", "desktop"), a["sha256"], a["url"])
                    for a in artifacts)
        require(all(re.fullmatch(r"[!-~]+", field) for row in rows for field in row),
                "sidecar fields require printable ASCII without spaces")
        args.sidecar_out.parent.mkdir(parents=True, exist_ok=True)
        args.sidecar_out.write_bytes("".join(" ".join(row) + "\n" for row in rows).encode("ascii"))
    return json.dumps(data, ensure_ascii=False, indent=2)


def render(args):
    pins, pending = ledger()
    if args.command == "validate":
        return f"Validated {len(pins)} releases and {len(pending)} unpublished entries."
    tag = getattr(args, "version", None)
    items = pins.get(version(tag), pending) if tag is not None else pending
    if args.command == "manifest":
        return manifest(args, items)
    if args.command == "store-notes":
        limit = args.max_chars
        require(limit > 0, "max-chars must be positive")
        notes = "\n".join(f"- {i['title']}: {i['body']}" for i in items)
        if len(notes) > limit:
            notes = notes[:limit - 1].rstrip() + "…"
        return notes
    if tag:
        return markdown(tag, items)
    header = "# Changelog"
    if args.command == "whats-new-md":
        header = """---
title: "What's new"
description: "Orbist release notes and upcoming changes."
---"""
    sections = [header]
    if pending:
        sections.append(markdown("Unreleased", pending).rstrip())

    def order(tag):
        numbers = list(map(int, re.findall("[0-9]+", tag)))
        return (*numbers[:3], "-" not in tag, *numbers[3:])

    sections.extend(markdown(t, pins[t]).rstrip() for t in sorted(pins, key=order, reverse=True))
    return "\n\n".join(sections)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("validate")
    for command in ("changelog", "whats-new-md", "store-notes", "manifest"):
        sub = commands.add_parser(command)
        if command != "whats-new-md":
            sub.add_argument("--version", required=command == "manifest")
        if command == "store-notes":
            sub.add_argument("--max-chars", type=int, default=500)
        else:
            sub.add_argument("--out", type=Path)
        if command == "manifest":
            identity = read(ROOT / "packaging/release-identity.json")
            sub.add_argument("--channel", choices=identity["channels"], required=True)
            sub.add_argument("--base-url", default=identity["baseUrl"])
            sub.add_argument("--artifacts-json", type=Path)
            sub.add_argument("--sidecar-out", type=Path)
    args = parser.parse_args()
    try:
        result = render(args).rstrip()
        if args.command != "store-notes":
            result += "\n"
        if getattr(args, "out", None):
            args.out.parent.mkdir(parents=True, exist_ok=True)
            args.out.write_text(result, encoding="utf-8")
        else:
            sys.stdout.write(result)
    except (ValueError, OSError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
