# Orbist home

Start Orbist normally to use built-in defaults. To manage a fleet, pick a Git checkout and create `.orbist/config.toml` at its root. The examples use the source-built CLI. Replace `orbist --headless` with `orbist-headless` for the headless binary.

```toml
version = 1

[defaults.settings]
model = "shared-model"

[defaults.tools]
codex = "latest"

[device.laptop.settings]
model = "small-model"

[account.work.settings]
model = "work-model"
```

Use strings for settings and tool versions. Pin a tool with an exact semantic version. `latest` accepts an installed version. Put optional `include = ["tools.toml", "profiles/work.toml"]` above the tables. Paths are relative to `.orbist`. Within each layer the entrypoint wins over included modules. Resolve defaults, platform, profile, device, account and project in order. Selectors are exact. The profile defaults to the harness name. Version 0 top-level settings are read as defaults without rewriting Git.

```sh
orbist --headless config validate --repo ./agent-home
orbist --headless config explain --repo ./agent-home --device laptop --account work --json
orbist --headless config diff --repo ./agent-home --device laptop --account work
orbist --headless config apply --repo ./agent-home --device laptop --account work --trust --inherit --install-tools
```

Review all layers and referenced files before granting trust. Use `--harness codex|claude|agy|pi`. By default only the selected account changes. `--inherit` approves the captured inputs for subsequent managed launches on this machine. Existing system logins remain independent. To opt in a standalone directory, replace `--inherit` with `--standalone PATH`. Unmanaged files and local edits block replacement. Keep the runtime store outside the checkout.

Use `[defaults.assets]` to map a destination such as `"skills/review/SKILL.md"` to a repository file such as `"skills/bank/review/SKILL.md"`. Keep secret values in the vault. Use `[defaults.mcp]` to map server names to executables and `[defaults.hooks]` to map supported events to commands. Hooks run code. Codex and Claude accept `system1 = true` under `[defaults]` to add the Orbist prompt hook. Configure provider credentials separately. Native skills remain available offline. Pi requires an extension for MCP.

## Import without changing the source

```sh
orbist --headless config migrate --source ./old-agent-home --repo ./new-home
orbist --headless config migrate --source ./old-agent-home --repo ./new-home --write
orbist --headless config migrate --local --source "$HOME" --repo ./local-import
```

Use a local Git checkout for repository import. Choose a fresh destination. For a machine, review the warning, files and exclusions before repeating with `--write --acknowledge`. **Local setup may contain secrets and private instructions.** Inspect the result before committing or sharing it. Import does not execute recipes. Add the reviewed output to Git separately.

## Review, deploy and recover

Run `config propose --repo PATH` to preview the selected target. Add `--trust --publish` to submit the captured TOML changes from a disposable checkout using Git and authenticated `gh`. Start from the current `main` commit. Commit changes to external assets separately. The built-in `orbist-config` skill supplies First Mate with the same workflow through Orbist MCP.

Run `config follow --repo PATH --trust --inherit` on the authorized coordinator. It checks the origin’s main branch once per minute, or local main for a repository with no origin. Use `--once` for a single check. Start with one machine. After verification, add one `--recipient FINGERPRINT` per paired work desktop. Each recipient can read the entire approved configuration, including other target layers. Omitting recipients on a new approval withdraws sharing.

On a paired desktop use `config sync --trust --inherit` to follow its home over the encrypted connection. Upgrade both peers before syncing. Older, unsequenced replies are refused. A restored home must publish a sequence above the last accepted one to change the configuration. Add `--once` for a single pull. Keep the process running for reconnect and catch-up. Both commands require separate `--install-tools` authorization to install missing versions. Node and npm must already be available for npm-based tools.

Use `config doctor --repo PATH --account NAME` to compare desired and applied revisions. Stop continuous reconciliation before recovery. `config repair --repo PATH --account NAME --trust` restores missing managed files. `config rollback --account NAME` restores the preceding account snapshot without the checkout. Revert the change in Git for permanent recovery.

After release publication, pass `--trusted-home PATH` to the Unix installer or `-TrustedHome PATH` to PowerShell to authorize provisioning and inheritance. Add `--enroll-home ADDRESS --pin FINGERPRINT` or `-EnrollHome ADDRESS -Pin FINGERPRINT` to request enrollment. Verify the fingerprint independently. A mismatch stops enrollment before saving a request or applying the trusted home. Approve the pending request on the home computer.

See [product requirements](product.md#n03), [ownership decision](adr/0016-orbist-home.md) and [verification status](acceptance.md).
