# Failure and recovery journeys

These 35 additions cover all 19 acceptance cases. 20 are active and 15 are pending. The [edge tables](edge-cases/README.md) describe each setup and expected outcome.

Run a pending case with `heavy cargo test -p orbist-sim --test i04_delivery -- --ignored scope_forge_delivery_ids_by_origin`. A failing simulation can expose a missing simulator path. Check the corresponding entry point before attributing a failure to shipped code.

The Unix companion uses native pairing frames. The headless service tests use a separate TLS client and the v1 fixtures. Neither verifies a physical phone, deployed relay or live tailnet.

## Priority order

Prioritize unauthorized execution, data loss and disclosure, then incorrect decisions and lost work.

| Rank | Pending case | Observed with ignored tests enabled | Required behavior | Start in |
| ---: | --- | --- | --- | --- |
| 1 | R01-E19 | One native launch after the pin changed. | Bind approval to the selected account across restart. | [`crates/engine/src/execution/binding.rs`](../crates/engine/src/execution/binding.rs) |
| 2 | N05-E26 | The simulator returns `Unsupported` before it can establish safe dispatch. | Fence starts from the former coordinator before reconnect. | [`crates/sim/src/journey/notices.rs`](../crates/sim/src/journey/notices.rs) |
| 3 | I08-E22 | Remote work starts while data remains unopened. | Block local and remote starts while upgraded data needs manual recovery. | [`crates/sim/src/journey/updates.rs`](../crates/sim/src/journey/updates.rs) |
| 4 | I09-E14 | The sink records an upload after revocation. | Recheck the uploader’s identity before releasing queued diagnostics. | [`crates/sim/src/journey/viewers.rs`](../crates/sim/src/journey/viewers.rs) |
| 5 | I06-E22 | An earlier attachment remains on disk after rejection. | Validate the whole photo batch before persisting attachments. | [`crates/headless/src/phone/mod.rs`](../crates/headless/src/phone/mod.rs) |
| 6 | I02-E18 | Enter sends the draft to the follow-up question. | Keep typed answers bound to the card revision seen. | [`crates/desktop/src/ui/cards.rs`](../crates/desktop/src/ui/cards.rs) |
| 7 | N08-E41 | A worker mid-migration receives the early task. | Exclude incompatible workers until rollout recovery completes. | [`crates/sim/src/journey/updates.rs`](../crates/sim/src/journey/updates.rs) |
| 8 | N03-E48 | The reported applied value advances to v2. | Fence delayed setting receipts after worker removal. | [`crates/sim/src/journey/settings.rs`](../crates/sim/src/journey/settings.rs) |
| 9 | I07-E30 | The second ask collides with the first phone’s receipt. | Namespace engine ask receipts by paired phone. | [`crates/headless/src/phone/mod.rs`](../crates/headless/src/phone/mod.rs) |
| 10 | N07-E38 | Headroom jumps from 0 to 80 before reset. | Keep stale readings from restoring headroom before reset. | [`crates/engine/src/execution/pools.rs`](../crates/engine/src/execution/pools.rs) |

## Test index

| Edge | Layer | Status | Test |
| --- | --- | --- | --- |
| [I01-E18](edge-cases/i01.md) | integration | active | [`crates/headless/tests/local_api.rs`](../crates/headless/tests/local_api.rs) · `replay_ask_after_lost_reply_and_restart` |
| [I02-E17](edge-cases/i02.md) | integration | active | [`crates/desktop/tests/live.rs`](../crates/desktop/tests/live.rs) · `stale_reply_cannot_overwrite_the_winner` |
| [I02-E18](edge-cases/i02.md) | integration | pending | [`crates/desktop/tests/live.rs`](../crates/desktop/tests/live.rs) · `refresh_cannot_retarget_a_typed_reply` |
| [I03-E22](edge-cases/i03.md) | scenario | active | [`crates/sim/tests/i03_accounts.rs`](../crates/sim/tests/i03_accounts.rs) · `duplicate_charge_after_restart_is_account_scoped` |
| [I04-E17](edge-cases/i04.md) | scenario | pending | [`crates/sim/tests/i04_delivery.rs`](../crates/sim/tests/i04_delivery.rs) · `scope_forge_delivery_ids_by_origin` |
| [I05-E22](edge-cases/i05.md) | scenario | active | [`crates/sim/tests/i05_tools.rs`](../crates/sim/tests/i05_tools.rs) · `return_after_restart_discards_old_browser_input` |
| [I06-E20](edge-cases/i06.md) | integration | active | [`crates/headless/tests/local_api.rs`](../crates/headless/tests/local_api.rs) · `opposing_clients_spend_one_approval` |
| [I06-E21](edge-cases/i06.md) | integration | active | [`crates/headless/src/phone/tests.rs`](../crates/headless/src/phone/tests.rs) · `reject_modified_push_fixtures` |
| [I06-E22](edge-cases/i06.md) | integration | pending | [`crates/headless/src/phone/tests.rs`](../crates/headless/src/phone/tests.rs) · `rejected_photo_batch_leaves_no_private_files` |
| [I07-E29](edge-cases/i07.md) | integration | active | [`crates/headless/src/phone/tests.rs`](../crates/headless/src/phone/tests.rs) · `offline_phone_cannot_replay_after_revocation` |
| [I07-E30](edge-cases/i07.md) | integration | pending | [`crates/headless/src/phone/tests.rs`](../crates/headless/src/phone/tests.rs) · `same_outbox_key_is_private_to_each_phone` |
| [I07-E31](edge-cases/i07.md) | integration | active | [`crates/headless/src/phone/tests.rs`](../crates/headless/src/phone/tests.rs) · `late_push_cannot_restore_revoked_access` |
| [I07-E32](edge-cases/i07.md) | integration | active | [`crates/mobile/src/tests.rs`](../crates/mobile/src/tests.rs) · `one_invitation_race_then_offline_removal` |
| [I08-E21](edge-cases/i08.md) | scenario | active | [`crates/sim/tests/i08_compatibility.rs`](../crates/sim/tests/i08_compatibility.rs) · `upgrade_running_assignment_and_setting` |
| [I08-E22](edge-cases/i08.md) | scenario | pending | [`crates/sim/tests/i08_compatibility.rs`](../crates/sim/tests/i08_compatibility.rs) · `block_dispatch_from_unrecoverable_home` |
| [I09-E14](edge-cases/i09.md) | scenario | pending | [`crates/sim/tests/i09_diagnostics.rs`](../crates/sim/tests/i09_diagnostics.rs) · `revoked_phone_cannot_flush_queued_export` |
| [N01-E22](edge-cases/n01.md) | integration | active | [`crates/desktop/tests/live.rs`](../crates/desktop/tests/live.rs) · `a_project_draft_survives_service_loss_in_the_open_window` |
| [N01-E23](edge-cases/n01.md) | integration | pending | [`crates/desktop/tests/live.rs`](../crates/desktop/tests/live.rs) · `a_delayed_click_does_not_open_a_replacement_question` |
| [N02-E22](edge-cases/n02.md) | scenario | active | [`crates/sim/tests/n02_enrollment.rs`](../crates/sim/tests/n02_enrollment.rs) · `isolate_late_attempt_output` |
| [N02-E23](edge-cases/n02.md) | scenario | pending | [`crates/sim/tests/n02_enrollment.rs`](../crates/sim/tests/n02_enrollment.rs) · `recheck_checkpoint_destination` |
| [N03-E47](edge-cases/n03.md) | scenario | active | [`crates/sim/tests/n03_configuration.rs`](../crates/sim/tests/n03_configuration.rs) · `isolate_conflicted_setting_on_reconnect` |
| [N03-E48](edge-cases/n03.md) | scenario | pending | [`crates/sim/tests/n03_configuration.rs`](../crates/sim/tests/n03_configuration.rs) · `fence_revoked_apply` |
| [N04-E21](edge-cases/n04.md) | scenario | active | [`crates/sim/tests/n04_context.rs`](../crates/sim/tests/n04_context.rs) · `separate_project_evidence_after_restart` |
| [N04-E22](edge-cases/n04.md) | scenario | pending | [`crates/sim/tests/n04_context.rs`](../crates/sim/tests/n04_context.rs) · `remember_late_decision_in_original_project` |
| [N05-E25](edge-cases/n05.md) | scenario | active | [`crates/sim/tests/n05_failover.rs`](../crates/sim/tests/n05_failover.rs) · `stale_replica_cannot_restore_spent_grant` |
| [N05-E26](edge-cases/n05.md) | scenario | pending | [`crates/sim/tests/n05_failover.rs`](../crates/sim/tests/n05_failover.rs) · `fence_worker_start_after_handoff` |
| [N06-E30](edge-cases/n06.md) | scenario | active | [`crates/sim/tests/n06_recovery.rs`](../crates/sim/tests/n06_recovery.rs) · `reconcile_absence_after_partition` |
| [N06-E31](edge-cases/n06.md) | scenario | active | [`crates/sim/tests/n06_recovery.rs`](../crates/sim/tests/n06_recovery.rs) · `revoke_between_absence_and_retry` |
| [N06-E32](edge-cases/n06.md) | scenario | pending | [`crates/sim/tests/n06_recovery.rs`](../crates/sim/tests/n06_recovery.rs) · `clear_unknown_after_confirmed_absence` |
| [N07-E37](edge-cases/n07.md) | scenario | active | [`crates/sim/tests/n07_accounts.rs`](../crates/sim/tests/n07_accounts.rs) · `recheck_sibling_after_restart` |
| [N07-E38](edge-cases/n07.md) | scenario | pending | [`crates/sim/tests/n07_accounts.rs`](../crates/sim/tests/n07_accounts.rs) · `reject_delayed_pre_cutoff_sample` |
| [N08-E40](edge-cases/n08.md) | scenario | active | [`crates/sim/tests/n08_updates.rs`](../crates/sim/tests/n08_updates.rs) · `recover_interrupted_member` |
| [N08-E41](edge-cases/n08.md) | scenario | pending | [`crates/sim/tests/n08_updates.rs`](../crates/sim/tests/n08_updates.rs) · `withhold_work_from_interrupted_member` |
| [R01-E19](edge-cases/r01.md) | scenario | pending | [`crates/sim/tests/r01_reuse.rs`](../crates/sim/tests/r01_reuse.rs) · `refuse_repin_under_old_approval` |
| [R02-E15](edge-cases/r02.md) | scenario | active | [`crates/sim/tests/r02_gates.rs`](../crates/sim/tests/r02_gates.rs) · `concurrent_identical_fleets_are_isolated` |
