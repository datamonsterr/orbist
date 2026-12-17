---
title: Headless
description: Plan a coordinator or worker that stays online when the laptop closes.
---

A headless machine runs without the desktop window. Run `orbist --headless <SUBCOMMAND>` and name the subcommand. A bare `orbist --headless` prints a notice on stderr and starts the `coordinator`, so name it to avoid surprises. Run `orbist --headless --help` for the full list and `orbist --headless <SUBCOMMAND> --help` for its flags. Installers ship only the `orbist` binary. `orbist-headless` exists only when you build from source, and takes the same subcommands.

| Subcommand | What it does |
| --- | --- |
| `coordinator` | Run the coordinator that issues pairing offers and assigns work. |
| `worker` | Run the printed `orbist worker --join <code>` or read a pairing token from `--join-file PATH` or `--join -` (stdin). |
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
curl -fsSL https://orbister.github.io/orbist/install.sh | sh -s -- --headless --yes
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

Both machines must be on the same tailnet. Use the machine's Tailscale IP (`tailscale ip -4`) wherever the [LAN steps](#pair-over-a-lan) say `<LAN_IP>`.

With a desktop, open Devices, check the target identity, choose its role and [trust profile](../settings/), and copy the single-use join command to the intended machine. Its credential is scoped to that device and role. Keep it private.

For CLI pairing, follow [Pair over a LAN](#pair-over-a-lan) using the Tailscale address.

A worker refused with "device is already enrolled" has already used its offer. If it still has its saved `--state`, restart it with that same `--state` to resume. Otherwise [revoke it](#remove-or-replace-a-worker) first, then enroll it again.

To let a headless host approve another computer's `request-desktop` without a Settings screen, run `orbist --headless allow-desktop FINGERPRINT --role worker` on that host (the coordinator must be running with its listener for other computers on).

## Pair over a LAN

Start the coordinator on its reachable LAN address, for example
```sh
orbist --headless coordinator --node lan --name desk --bind 192.168.1.10
```
On each worker, run the latest printed `orbist worker --join <code>` line or scan the terminal QR for the same command. No desktop, manual fingerprint exchange, `--offer` or restart is needed. Allow TCP to the coordinator port (default 4100) and the temporary pairing port on the trusted LAN. A fresh code appears after every use or ten minutes. Keep terminal output private. Anyone with a live code can claim its worker slot.

Both sides automatically authenticate the TLS fingerprints with the code. The worker receives its pinned offer over TLS. Only the short code appears in the command. To keep even that out of history, paste the code at `orbist worker --join -` or use `orbist worker --join-file PATH`.

Look for `enrolled` on the worker and `session worker-…: ok` on the coordinator. Check `orbist --headless status` on the coordinator. For a refused or expired code, use the latest printed line from the intended coordinator.

### Manual pinned offers

Both sides pin each other's key fingerprint. The offer carries the coordinator's key, so the worker needs no `--pin` for the coordinator.

1. On the worker, print its key fingerprint: `orbist --headless remote-key --state DIR`. Use the `--state` the worker will run with (default `~/.local/state/orbist/worker`, or `$XDG_STATE_HOME/orbist/worker`).
2. On the coordinator, start with the pin and the offer: `orbist --headless coordinator --node lan --name desk --bind <LAN_IP> --port <PORT> --pin box=<FINGERPRINT> --offer box=worker`. Without the pin it fails with `missing --pin for box`, followed by the exact `remote-key` command to run.
3. The coordinator prints `offer box <TOKEN>` and a ready-to-paste line starting `join box:` with the worker command, for example `orbist --headless worker --node lan --name box --join -`. Run it on the worker and paste the token at the prompt (stdin). Alternative: `--join-file PATH`, a regular file of at most 4096 bytes. On Unix it must be owned by you and `chmod 600` (a file accessible by group or others is refused); symlinks are followed and the target is checked. On Windows its access rights are not checked.
4. Never paste the offer token into the command line. Other users can see process arguments and shells can save them in history.

## Submit work

The headless CLI has no submit command. Submit tasks from the desktop app or through MCP.

- Desktop app: connect the desktop to the coordinator (Settings, Devices), open the project and add the task there. Progress and results appear in the task view.
- MCP: register `orbist --headless mcp --agent TASK --state DIR` as an MCP server in your coding agent's configuration, for example `{"mcpServers": {"orbist": {"command": "orbist", "args": ["--headless", "mcp", "--agent", "TASK", "--state", "DIR"]}}}`. The server talks to the running coordinator that owns `DIR` over its local socket. `task_create` creates a task and queues it, `task_assign` places it on a paired worker, and `crew_launch` starts a new run. Both creation and launch require a nonempty `criteria` string. Use `No automated check` for an explicit waiver. Steer a run with `crew_steer`, and let the agent publish a progress report with `report_publish`. Read results with `task_status` or in the desktop task view.

## Remove or replace a worker

`forget-desktop FINGERPRINT` removes only a desktop key allowed with `allow-desktop`. It does not remove workers. Use `retire` for workers; each subcommand takes `--state DIR` (the coordinator's state) and the machine's node key, which for a paired worker is its `remote-key` fingerprint. `retire` opens the coordinator's store directly, so stop the coordinator first.

- `retire preview NODE` shows what retiring would block or move.
- `retire start NODE` runs the stages in order: drain, wait for runs, resolve dependencies, revoke trust, forget the machine. `--mode` is `wait-for-active-runs` (default, waits up to `--wait-secs`, default 3600), `fail-if-busy`, or `interrupt-and-stop`. `--keep-trust` skips revoking trust, `--keep-machine` keeps it listed, and `--dry-run` reports the stages without changing anything. Run it again to resume.
- `retire status NODE` shows progress and `retire abort NODE` stops the retirement and resumes new work on the machine.
- `retire emergency-revoke NODE --reason TEXT` revokes a lost or compromised machine at once, without draining its runs.

After a restart, the coordinator trusts only the keys passed with `--pin`. Starting with `--offer NAME=...` but no `--pin NAME=...` fails with `missing --pin for NAME`. Dropping both leaves that worker's key out of the trusted list, so the coordinator no longer accepts its connections. Retire the machine in the store as well, so it stays removed.

To enroll the same device again, restart the coordinator with a fresh `--offer NAME=worker` and the worker's `--pin`, then run the printed `join` line on the worker. Reuse the worker's `--state` to keep its key, or use a new `--state` and pin its new `remote-key` fingerprint.

### Troubleshooting remote and pinning

- A worker that reports `refused: the coordinator refused this computer (not pinned or trusted)` has a key the coordinator does not know. On the worker, run `orbist --headless remote-key --state DIR`, then restart the coordinator with `--pin NAME=FINGERPRINT`. The coordinator log shows the worker address and the first characters of the key, so you can match the fingerprint. A worker that reports only `connection closed` is talking to a coordinator that predates this reason; check its pins the same way.
- `orbist --headless remote --state DIR` reports `no saved home link at DIR/remote.json` when that directory has not joined a home. Run `orbist --headless remote-join <link> --state DIR` first, or pass the `--state` you joined with.

## Close the laptop

Confirm the remote coordinator is active and work runs away from the laptop. Reopen the project later to recover progress by task identity. If a worker disappears during an external action, check its outcome before retrying. See [failover](../principles/#keep-one-active-coordinator).
