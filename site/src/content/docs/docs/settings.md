---
title: Settings
description: Choose where work can run, what each machine may access and how it updates.
---

These controls describe the planned desktop. Capacity and authority are separate. A dedicated build server can still have restricted access.

## Machine presets

In Devices, choose a starting point and apply limits for CPU, RAM, disk, network, GPU, battery, temperature and working hours.

| Preset | Intended use |
| --- | --- |
| Dedicated | Reserve the machine for crew work. |
| Balanced | Share it with everyday interactive work. |
| Background | Leave room for foreground apps. |
| Paused | Accept no new work. |

## Trust profiles

- **Personal** can use authorized personal settings.
- **Worker** receives settings scoped to its assignment.
- **Restricted** uses only the narrower grants you explicitly give it.

Check the operation and destination before approving secret access.

## Project overrides

Set project priority, tool versions, skills, environment references and routing constraints over machine defaults. Managed policy and local harness limits still apply. Check the effective value, its source and the last revision applied on the worker. Tasks needing a newer revision wait for sync.

## Provider accounts

An account lists eligible machines. Device-bound sign-ins stay on their original host. Routing filters by policy, model, account, quota and capacity before ranking choices. If an explicit selection becomes unavailable, the task waits or reports a refusal.

## Version

Choose Stable or Nightly and decide separately whether to enable automatic installation. Review [updates](../updates/) before changing a coordinator's channel.
