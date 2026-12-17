---
title: Updates
description: How signed updates will roll out across the desktop and fleet.
---

The Foundation stage ships source archives only. This page describes the planned in-app updater.

## Choose a channel

Stable follows regular releases. Nightly takes the newest version across both channels, including a stable release that supersedes its nightlies. If you switch back to Stable, Orbist waits for Stable to catch up before updating. Auto-update is a separate opt-in setting.

## Apply a release

Choose Check now to review the version and changes, then Update now to proceed. For a direct installation, the updater will verify the signature before applying the package. For a managed installation, use the upgrade command shown for the package manager that owns it, such as `brew upgrade PACKAGE` or `winget upgrade --id PACKAGE` with the installed identifier.

## Let the crew finish

During a drain, the machine stops accepting new tasks. Running work finishes or reaches a safe checkpoint before restart. If work cannot stop safely, the update waits. Opting into automatic updates keeps these checks in place.

## Match the fleet

The coordinator sets the target version for workers. Check each worker's compatibility before returning it to dispatch. Leave an incompatible worker out of rotation until it can update and reconnect.

If verification fails, keep the installed copy. If restart fails, roll back to the previous verified build and reconcile task state before accepting more work.

## After restart

One dismissible “What's new” card summarizes user-visible changes and links to the [release history](../whats-new/). Open it when you need the details.
