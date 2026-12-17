# Failure and recovery journeys

The Test index below lists the 35 original edge additions across 19 of the 24 acceptance cases (I01–I09, N01–N08, R01–R02); N09–N12 are covered in the Personal cloud priority section below, and N09–N13 are tracked in the [edge tables](edge-cases/README.md) (712 total edge cases across all 24 acceptance cases).

Run the forge restart case with `heavy cargo test -p orbist-sim --test i04_delivery scope_forge_delivery_ids_by_origin`. A failing simulation can expose a missing simulator path. Check the corresponding entry point before attributing a failure to shipped code.

The [coordinator integration test](../crates/headless/tests/phone.rs) uses a Rust client on the same native transport as the Unix companion. Physical phones, a deployed relay and a live tailnet still need verification.

## System 1 priority for T5

Run these [ADR 0009](adr/0009-system1.md) journeys end to end in the multi-device simulator. Use independent journals, a virtual clock, controllable links and recorded harnesses. Assert actual outbound calls and durable receipts across restart. Each edge links to its Rust test.

| Edge | Status | Devices | Action | Observable result |
| --- | --- | --- | --- | --- |
| [N03-E49](edge-cases/n03.md#system-1) | active | Home and worker A with Claude, Codex, ACP and standalone hook, worker B unchanged | Toggle skills and terse once in Decisions | Next supported prompts on A contain one matching description and one preset from the same revision, B receives neither |
| [N03-E50](edge-cases/n03.md#system-1) | active | Home and worker with two projects, managed launch and standalone proxy | Disable pruning for one project then clear override | Only target project bypasses pruning, clearing restores computer default on both paths |
| [N03-E51](edge-cases/n03.md#system-1) | active | Home and partitioned worker | Edit chain while worker offline then replay stale acknowledgment | Last applied local rules remain usable, disclosure waits for fresh authority, newest revision applies once on reconnect |
| [N07-E44](edge-cases/n07.md#system-1) | active | Home and two workers with multiple logins | Replay placement under quota and power changes | Same snapshot gives identical worker and account order, zero judge calls and tokens for either ranking |
| [N07-E45](edge-cases/n07.md#system-1) | active | Home and two workers with fake provider | Restart then vary task, policy or tied choices separately | Identical residual tie reuses one valid answer, each changed tie asks once, singleton never asks |
| [N07-E54](edge-cases/n07.md#system-1) | active | Home and worker holding private spill | Compact conversation then restart local service and page to EOF | Owner reconstructs exact original locally including omitted middle, peer has no bytes |
| [R01-E20](edge-cases/r01.md#system-1) | active | Home and clean worker with recorded harness | Run placement, skills, compression, proxy and hook with helper executables absent | Orbist delivers selected descriptions and compact output without spawning so, otherskill or tokimi |
| [I03-E26](edge-cases/i03.md#system-1) | active | Home and two workers reusing a turn ID | Mix standalone and managed turns offline then replay after restart | Distinct origins counted once each, replay changes no totals, reporting opt-out respected |
| [I06-E24](edge-cases/i06.md#system-1) | active | Home and worker with delayed provider | Revoke approving device between send and answer | Discard late output, no fallback send or cache write, retain known cost and local rules |

## Personal cloud priority

Run these [ADR 0010](adr/0010-personal-cloud.md) journeys in the multi-device simulator with independent durable stores, virtual time, synthetic keys and recorded provider calls. Restart at each acknowledgment boundary and compare external effects as well as journal entries.

1. **Protect authority** ([N09-E16–20](edge-cases/n09.md#personal-cloud), [N05-E29–32](edge-cases/n05.md#personal-cloud)). Migrate during writes, lose the activation reply, partition the witness and kill the coordinator. Reconnect stale writers and move back to Local. Assert one current writer, intact approvals and zero witness replicas.
2. **Recover after loss** ([N10-E03–08](edge-cases/n10.md#personal-cloud), [N06-E37–40](edge-cases/n06.md#personal-cloud)). Sign in on a replacement, test phone approval then lose all devices. Recover two defaults and one isolated workspace with matching kits. Cancel and retry preview. Compare standby edits with Cloud backup off and on.
3. **Revoke before replay** ([I07-E33–35](edge-cases/i07.md#personal-cloud), [N10-E12–18](edge-cases/n10.md#personal-cloud)). Queue conflicting offline changes and phone decisions, revoke while hosts sleep and reconnect twice across failover. Check last confirmed copy, refusals, single effects, one generic alert and zero traffic in strict offline mode.
4. **Work without hosted dependencies** ([N02-E24–26](edge-cases/n02.md#personal-cloud), [N09-E02–13](edge-cases/n09.md#personal-cloud), [I06-E29–30](edge-cases/i06.md#personal-cloud)). Pair across networks, switch direct to relay and back, cut central services and replay inbox deliveries. Race Managed limits independently of shared account usage. Check local work continues.
5. **Rebuild under load** ([N11-E01–13](edge-cases/n11.md#personal-cloud), [N03-E59–65](edge-cases/n03.md#personal-cloud), [N12-E02–08](edge-cases/n12.md#personal-cloud)). Recreate a worker, inspect sanitized history, interrupt setup and rotate a lease. Resume without repeating steps. Partition the laptop, heat it under load and replay retired sleep and wake controls after restart. Verify safe placement, rejection of both commands, history and deferred maintenance.

## Test index

| Edge | Layer | Status | Test |
| --- | --- | --- | --- |
| [I01-E18](edge-cases/i01.md) | integration | active | [`crates/headless/tests/local_api.rs`](../crates/headless/tests/local_api.rs) · `replay_ask_after_lost_reply_and_restart` |
| [I02-E17](edge-cases/i02.md) | integration | active | [`crates/desktop/tests/live.rs`](../crates/desktop/tests/live.rs) · `stale_reply_cannot_overwrite_the_winner` |
| [I02-E18](edge-cases/i02.md) | integration | active | [`crates/desktop/tests/live.rs`](../crates/desktop/tests/live.rs) · `refresh_cannot_retarget_a_typed_reply` |
| [I03-E22](edge-cases/i03.md) | scenario | active | [`crates/sim/tests/i03_accounts.rs`](../crates/sim/tests/i03_accounts.rs) · `duplicate_charge_after_restart_is_account_scoped` |
| [I04-E17](edge-cases/i04.md) | scenario | active | [`crates/sim/tests/i04_delivery.rs`](../crates/sim/tests/i04_delivery.rs) · `scope_forge_delivery_ids_by_origin` |
| [I05-E22](edge-cases/i05.md) | scenario | active | [`crates/sim/tests/i05_tools.rs`](../crates/sim/tests/i05_tools.rs) · `return_after_restart_discards_old_browser_input` |
| [I06-E20](edge-cases/i06.md) | integration | active | [`crates/headless/tests/local_api.rs`](../crates/headless/tests/local_api.rs) · `opposing_clients_spend_one_approval` |
| [I06-E21](edge-cases/i06.md) | integration | active | [`crates/headless/src/phone/fixtures.rs`](../crates/headless/src/phone/fixtures.rs) · `reject_modified_push_fixtures` |
| [I06-E22](edge-cases/i06.md) | integration | active | [`crates/headless/src/phone/tests.rs`](../crates/headless/src/phone/tests.rs) · `rejected_photo_batch_leaves_no_private_files` |
| [I07-E29](edge-cases/i07.md) | integration | active | [`crates/headless/src/phone/tests.rs`](../crates/headless/src/phone/tests.rs) · `offline_phone_cannot_replay_after_revocation` |
| [I07-E30](edge-cases/i07.md) | integration | active | [`crates/headless/src/phone/tests.rs`](../crates/headless/src/phone/tests.rs) · `same_outbox_key_is_private_to_each_phone` |
| [I07-E31](edge-cases/i07.md) | integration | active | [`crates/headless/src/phone/tests.rs`](../crates/headless/src/phone/tests.rs) · `late_push_cannot_restore_revoked_access` |
| [I07-E32](edge-cases/i07.md) | integration | active | [`crates/mobile/src/tests.rs`](../crates/mobile/src/tests.rs) · `one_invitation_race_then_offline_removal` |
| [I08-E21](edge-cases/i08.md) | scenario | active | [`crates/sim/tests/i08_compatibility.rs`](../crates/sim/tests/i08_compatibility.rs) · `upgrade_running_assignment_and_setting` |
| [I08-E22](edge-cases/i08.md) | scenario | active | [`crates/sim/tests/i08_compatibility.rs`](../crates/sim/tests/i08_compatibility.rs) · `block_dispatch_from_unrecoverable_home` |
| [I09-E14](edge-cases/i09.md) | scenario | active | [`crates/sim/tests/i09_diagnostics.rs`](../crates/sim/tests/i09_diagnostics.rs) · `revoked_phone_cannot_flush_queued_export` |
| [N01-E22](edge-cases/n01.md) | integration | active | [`crates/desktop/tests/live.rs`](../crates/desktop/tests/live.rs) · `a_project_draft_survives_service_loss_in_the_open_window` |
| [N01-E23](edge-cases/n01.md) | integration | active | [`crates/desktop/tests/live.rs`](../crates/desktop/tests/live.rs) · `a_delayed_click_does_not_open_a_replacement_question` |
| [N02-E22](edge-cases/n02.md) | scenario | active | [`crates/sim/tests/n02_enrollment.rs`](../crates/sim/tests/n02_enrollment.rs) · `isolate_late_attempt_output` |
| [N02-E23](edge-cases/n02.md) | scenario | active | [`crates/sim/tests/n02_enrollment.rs`](../crates/sim/tests/n02_enrollment.rs) · `recheck_checkpoint_destination` |
| [N03-E47](edge-cases/n03.md) | scenario | active | [`crates/sim/tests/n03_configuration.rs`](../crates/sim/tests/n03_configuration.rs) · `isolate_conflicted_setting_on_reconnect` |
| [N03-E48](edge-cases/n03.md) | scenario | active | [`crates/sim/tests/n03_configuration.rs`](../crates/sim/tests/n03_configuration.rs) · `fence_revoked_apply` |
| [N04-E21](edge-cases/n04.md) | scenario | active | [`crates/sim/tests/n04_context.rs`](../crates/sim/tests/n04_context.rs) · `separate_project_evidence_after_restart` |
| [N04-E22](edge-cases/n04.md) | scenario | active | [`crates/sim/tests/n04_context.rs`](../crates/sim/tests/n04_context.rs) · `remember_late_decision_in_original_project` |
| [N05-E25](edge-cases/n05.md) | scenario | active | [`crates/sim/tests/n05_failover.rs`](../crates/sim/tests/n05_failover.rs) · `stale_replica_cannot_restore_spent_grant` |
| [N05-E26](edge-cases/n05.md) | scenario | active | [`crates/sim/tests/n05_failover.rs`](../crates/sim/tests/n05_failover.rs) · `fence_worker_start_after_handoff` |
| [N06-E30](edge-cases/n06.md) | scenario | active | [`crates/sim/tests/n06_recovery.rs`](../crates/sim/tests/n06_recovery.rs) · `reconcile_absence_after_partition` |
| [N06-E31](edge-cases/n06.md) | scenario | active | [`crates/sim/tests/n06_recovery.rs`](../crates/sim/tests/n06_recovery.rs) · `revoke_between_absence_and_retry` |
| [N06-E32](edge-cases/n06.md) | scenario | active | [`crates/sim/tests/n06_recovery.rs`](../crates/sim/tests/n06_recovery.rs) · `clear_unknown_after_confirmed_absence` |
| [N07-E37](edge-cases/n07.md) | scenario | active | [`crates/sim/tests/n07_accounts.rs`](../crates/sim/tests/n07_accounts.rs) · `recheck_sibling_after_restart` |
| [N07-E38](edge-cases/n07.md) | scenario | active | [`crates/sim/tests/n07_accounts.rs`](../crates/sim/tests/n07_accounts.rs) · `reject_delayed_pre_cutoff_sample` |
| [N08-E40](edge-cases/n08.md) | scenario | active | [`crates/sim/tests/n08_updates.rs`](../crates/sim/tests/n08_updates.rs) · `recover_interrupted_member` |
| [N08-E41](edge-cases/n08.md) | scenario | active | [`crates/sim/tests/n08_updates.rs`](../crates/sim/tests/n08_updates.rs) · `withhold_work_from_interrupted_member` |
| [R01-E19](edge-cases/r01.md) | scenario | active | [`crates/sim/tests/r01_reuse.rs`](../crates/sim/tests/r01_reuse.rs) · `refuse_repin_under_old_approval` |
| [R02-E15](edge-cases/r02.md) | scenario | active | [`crates/sim/tests/r02_gates.rs`](../crates/sim/tests/r02_gates.rs) · `concurrent_identical_fleets_are_isolated` |
