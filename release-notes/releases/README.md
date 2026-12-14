# Pinning releases

Before tagging, commit a file named after the tag, for example `v1.0.0.json`.

```json
{"version":"v1.0.0","entries":["release-foundation","source-distribution"]}
```

List the published entry IDs in display order. Never edit a published manifest
or the change records it references. Correct mistakes in a new entry. Alpha
tags such as `v1.1.0-alpha.1` can share entries with the eventual stable tag.
Exclusions reserve IDs and never render. Without a matching pin a new version
previews entries absent from all pins. Review that preview before pinning.

Add files under `../changes/` using the [foundation example](../changes/0001-release-foundation.json).
Use globally unique IDs, nonblank plain text, an array of documentation paths
and optionally an integer highlight rank (lowest first). Kinds are feature,
improvement, fix and removal. Areas are desktop, projects, crew, routing,
devices, security, settings, mobile, installation and releases.
Run `scripts/release-notes.py validate` then regenerate with
`scripts/release-notes.py changelog --out CHANGELOG.md`.
