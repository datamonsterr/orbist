---
title: Headless
description: Plan a coordinator or worker that stays online when the laptop closes.
---

A headless machine runs without the desktop window. Run `orbist --headless` with the coordinator or worker arguments.

## Choose the machine that stays awake

Put the active coordinator on an always-on Linux server or spare Mac. Keep files and required accounts available there or on reachable workers. Adding a worker alone leaves a laptop coordinator vulnerable to sleep.

## Start at boot

The planned [installer](../installation/#options) takes `--headless`. On Linux, run the service under a dedicated user with systemd. Once the unit is available, enable it with `systemctl --user enable --now UNIT`, replacing `UNIT` with the installed service name.

To start that user's service manager at boot and keep it after logout, run `loginctl enable-linger "$USER"` as the service user with appropriate authorization. Confirm the service stays reachable after logout. These systemd steps apply only to Linux.

If the service stops, inspect `journalctl --user -u UNIT`, correct the configuration and run `systemctl --user restart UNIT`. Confirm that the same machine reconnects before retrying any task.

## Pair over Tailscale

1. Connect both machines to the intended tailnet. In Devices, check the target identity and choose its role and [trust profile](../settings/).
2. Copy the single-use join command to the intended machine. Its credential is scoped to that device and role. Keep it private.
3. Confirm the pinned identity and applied settings before assigning work. If enrollment fails, request a fresh credential.

## Close the laptop

Confirm the remote coordinator is active and work runs away from the laptop. Reopen the project later to recover progress by task identity. If a worker disappears during an external action, check its outcome before retrying. See [failover](../principles/#keep-one-active-coordinator).
