---
title: Headless
description: Plan a coordinator or worker that stays online when the laptop closes.
---

A headless machine runs without the desktop window. `orbist --headless` requires a subcommand (`coordinator`, `worker`, `standby`, `witness`, or `service-unit`) and its flags.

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

Generate a service unit with `orbist --headless service-unit --platform <linux|macos|windows> <ARGUMENTS>...`, where `<ARGUMENTS>...` is the headless subcommand and its flags (for example `coordinator` or `worker --join PAIRING_TOKEN`). It prints the unit to stdout and the save and enable commands to stderr.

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

## Close the laptop

Confirm the remote coordinator is active and work runs away from the laptop. Reopen the project later to recover progress by task identity. If a worker disappears during an external action, check its outcome before retrying. See [failover](../principles/#keep-one-active-coordinator).
