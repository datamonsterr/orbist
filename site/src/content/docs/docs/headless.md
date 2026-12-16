---
title: Headless
description: Plan a coordinator or worker that stays online when the laptop closes.
---

A headless machine runs without the desktop window. Run `orbist --headless <SUBCOMMAND>` and name the subcommand. A bare `orbist --headless` prints a notice on stderr and starts the `coordinator`, so name it to avoid surprises. Run `orbist --headless --help` for the full list and `orbist --headless <SUBCOMMAND> --help` for its flags. Installers ship only the `orbist` binary. `orbist-headless` exists only when you build from source, and takes the same subcommands.

| Subcommand | What it does |
| --- | --- |
| `coordinator` | Run the coordinator that issues pairing offers and assigns work. |
| `worker` | Run a worker that joins a coordinator with a pairing token from `--join-file PATH` or `--join -` (stdin). |
| `standby` | Run a standby replica that follows the home coordinator. |
| `witness` | Run a witness replica that follows the home coordinator. |
| `service-unit` | Print a service unit that starts a headless command at boot. |
| `status` | Show each fleet member's health as the running coordinator sees it. |
| `mcp` | Serve Orbist actions to a coding agent over MCP on stdio. |
| `request-desktop` | Queue a desktop key and role for approval on this computer and print a link. |
| `allow-desktop` | Allow a desktop key and role on this computer and print a link. |
| `forget-desktop` | Remove an allowed desktop by key fingerprint. |
| `remote-key` | Print this computer's remote key fingerprint. |
| `remote-join` | Save a home link so this computer can reach its home computer. |
| `remote-leave` | Forget the saved home link. |
| `remote` | Proxy the home computer's local API over the saved link. |

## Check the fleet

Run `orbist --headless status` on the coordinator's computer to list every member with its role, health and last contact. Pass `--state DIR` when the coordinator uses a non-default state directory and `--json` for machine-readable output.

```text
desk (coordinator): connected, last contact just now
box (worker): connected, last contact 3s ago
lab (worker): unreachable, last seen 2026-12-16T10:00:00Z (45s ago)
  last failure: no heartbeat for 45s
  recovery: check that lab is online, then restart it with orbist --headless worker --state <its state directory>
```

A member is `unreachable` after three missed heartbeats (15 seconds) and returns to `connected` as soon as the restarted worker contacts the coordinator. A revoked or retired member shows `retired`. Without a running coordinator the command exits non-zero and names the state directory instead of printing an operating system error.

## Choose the machine that stays awake

Put the active coordinator on an always-on Linux server or spare Mac. Keep files and required accounts available there or on reachable workers. Adding a worker alone leaves a laptop coordinator vulnerable to sleep.

## Install on Unix

The Unix installer requires `curl`, `tar`, `awk` and either `sha256sum` or `shasum`. Older releases without `update-manifest.txt` also require `python3`. To install it, run the command for your system.

- Debian/Ubuntu — `sudo apt-get install -y python3`
- Fedora/RHEL — `sudo dnf install -y python3`
- Alpine — `sudo apk add python3`
- Arch — `sudo pacman -S --needed python`
- macOS — `brew install python`

Once the [planned installer](../installation/#options) is published, install to `~/.local/bin/orbist` with

```sh
curl -fsSL https://datamonsterr.github.io/orbist/install.sh | sh -s -- --headless --yes
```

## Start at boot

Generate a service unit with `orbist --headless service-unit --platform <linux|macos|windows> <ARGUMENTS>...`, where `<ARGUMENTS>...` is the headless subcommand and its flags (for example `coordinator` or `worker --join-file PATH`). It prints the unit to stdout and the save and enable commands to stderr.

On Linux, run the service under a dedicated user with systemd:

```sh
mkdir -p ~/.config/systemd/user
~/.local/bin/orbist --headless service-unit --platform linux coordinator > ~/.config/systemd/user/orbist.service
systemctl --user daemon-reload
systemctl --user enable --now orbist.service
loginctl enable-linger "$USER"
```

`loginctl enable-linger "$USER"` starts that user's service manager at boot and keeps it after logout (run as the service user with appropriate authorization). Confirm the service stays reachable after logout. These systemd steps apply only to Linux.

On macOS (`--platform macos`), save the output as `~/Library/LaunchAgents/dev.orbist.service.plist` and run `launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/dev.orbist.service.plist`. On Windows (`--platform windows`), save the output as `orbist-task.xml` and run `schtasks /create /tn Orbist /xml orbist-task.xml`.

If the Linux service stops, inspect `systemctl --user status orbist.service` and `journalctl --user -u orbist.service`, correct the configuration and run `systemctl --user restart orbist.service`. Confirm that the same machine reconnects before retrying any task.

## Pair over Tailscale

1. Connect both machines to the intended tailnet. In Devices, check the target identity and choose its role and [trust profile](../settings/).
2. Copy the single-use join command to the intended machine. Its credential is scoped to that device and role. Keep it private.
3. Confirm the pinned identity and applied settings before assigning work. If enrollment fails, request a fresh credential.

## Pair over a LAN

Both sides pin each other's key fingerprint. The offer carries the coordinator's key, so the worker needs no `--pin` for the coordinator.

1. On the worker, print its key fingerprint: `orbist --headless remote-key --state DIR`. Use the `--state` the worker will run with (default `~/.local/state/orbist/worker`, or `$XDG_STATE_HOME/orbist/worker`).
2. On the coordinator, start with the pin and the offer: `orbist --headless coordinator --node lan --name desk --bind <LAN_IP> --port <PORT> --pin box=<FINGERPRINT> --offer box=worker`. Without the pin it fails with `missing --pin for box`, followed by the exact `remote-key` command to run.
3. The coordinator prints `offer box <TOKEN>` and a ready-to-paste line starting `join box:` with the worker command, for example `orbist --headless worker --node lan --name box --join -`. Run it on the worker and paste the token at the prompt (stdin). Alternative: `--join-file PATH`, a regular file of at most 4096 bytes. On Unix it must be owned by you and `chmod 600` (a file accessible by group or others is refused); symlinks are followed and the target is checked. On Windows its access rights are not checked.
4. `--join TOKEN` still works but prints a warning: argv is visible to other local users and stored in shell history. The token is a single-use secret scoped to that device and role. Request a new offer if it leaks or expires.

Adding an offer currently requires restarting the coordinator with the new `--offer`.

### Troubleshooting remote and pinning

- A worker that reports `refused: the coordinator refused this computer (not pinned or trusted)` has a key the coordinator does not know. On the worker, run `orbist --headless remote-key --state DIR`, then restart the coordinator with `--pin NAME=FINGERPRINT`. The coordinator log shows the worker address and the first characters of the key, so you can match the fingerprint. A worker that reports only `connection closed` is talking to a coordinator that predates this reason; check its pins the same way.
- `orbist --headless remote --state DIR` reports `no saved home link at DIR/remote.json` when that directory has not joined a home. Run `orbist --headless remote-join <link> --state DIR` first, or pass the `--state` you joined with.

## Close the laptop

Confirm the remote coordinator is active and work runs away from the laptop. Reopen the project later to recover progress by task identity. If a worker disappears during an external action, check its outcome before retrying. See [failover](../principles/#keep-one-active-coordinator).
