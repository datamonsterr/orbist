use super::*;

fn opts() -> RetirementOptions {
    RetirementOptions::default()
}

fn status(r: &RetirementRecord, st: RetirementStage) -> Option<StageStatus> {
    r.stage(st).map(|s| s.status)
}

#[test]
fn options_default_safely_and_reject_unknown_or_wipe_fields() -> Result<(), serde_json::Error> {
    let o: RetirementOptions = serde_json::from_str("{}")?;
    assert_eq!(o, RetirementOptions::default());
    assert!(o.revoke_trust && o.forget_machine);
    assert_eq!(o.wait_timeout_secs, DEFAULT_RETIRE_WAIT_SECS);
    assert!(serde_json::from_str::<RetirementOptions>(r#"{"wipe":{"goatData":true}}"#).is_err());
    assert!(serde_json::from_str::<RetirementOptions>(r#"{"powerOff":"provider_hook"}"#).is_err());
    Ok(())
}

#[test]
fn records_ignore_unknown_fields_from_newer_coordinators() -> Result<(), serde_json::Error> {
    let rec: RetirementRecord = serde_json::from_value(serde_json::json!({
        "nodeId": "node-11",
        "options": {},
        "state": "waiting",
        "createdAtMs": 1,
        "updatedAtMs": 2,
        "stages": [{"stage": "wait_runs", "status": "waiting", "attempts": 1, "later": 1}],
        "later": true
    }))?;
    assert_eq!(rec.state, RetirementState::Waiting);
    assert_eq!(
        status(&rec, RetirementStage::WaitRuns),
        Some(StageStatus::Waiting)
    );
    Ok(())
}

#[test]
fn invalid_wait_timeout_is_refused() {
    let mut o = opts();
    assert!(validate_options(&o).is_ok());
    o.wait_timeout_secs = MAX_RETIRE_WAIT_SECS + 1;
    let err = validate_options(&o).err();
    assert_eq!(err.map(|e| e.reason), Some("invalid_options"));
}

#[test]
fn new_record_skips_unrequested_stages_and_runs_in_order() {
    let mut o = opts();
    o.forget_machine = false;
    let r = new_record("node-11", None, o, RetirementPreview::default(), false, 10);
    assert_eq!(r.state, RetirementState::Running);
    assert_eq!(
        status(&r, RetirementStage::ForgetMachine),
        Some(StageStatus::Skipped)
    );
    assert_eq!(
        status(&r, RetirementStage::RevokeTrust),
        Some(StageStatus::Pending)
    );
    assert_eq!(next_stage(&r), Some(RetirementStage::Drain));
    let order: Vec<_> = r.stages.iter().map(|s| s.stage).collect();
    assert_eq!(order, RetirementStage::ALL.to_vec());

    let dry = new_record(
        "node-11",
        None,
        opts(),
        RetirementPreview::default(),
        true,
        10,
    );
    assert_eq!(dry.state, RetirementState::Planned);
    assert!(dry.state.is_settled());
}

#[test]
fn stages_advance_wait_fail_and_resume_from_failed_stage() -> Result<(), Refusal> {
    let mut r = new_record(
        "node-11",
        Some("worker-b".to_owned()),
        opts(),
        RetirementPreview::default(),
        false,
        1,
    );
    set_stage(
        &mut r,
        RetirementStage::Drain,
        StageStatus::Running,
        StageUpdate::default(),
        2,
    );
    set_stage(
        &mut r,
        RetirementStage::Drain,
        StageStatus::Done,
        StageUpdate::detail("drained"),
        3,
    );
    assert_eq!(r.stage(RetirementStage::Drain).map(|s| s.attempts), Some(1));
    assert_eq!(next_stage(&r), Some(RetirementStage::WaitRuns));

    set_stage(
        &mut r,
        RetirementStage::WaitRuns,
        StageStatus::Waiting,
        StageUpdate::detail("1 active run"),
        4,
    );
    assert_eq!(r.state, RetirementState::Waiting);

    set_stage(
        &mut r,
        RetirementStage::WaitRuns,
        StageStatus::Failed,
        StageUpdate::detail("timeout").with_reason("wait_timeout"),
        5,
    );
    assert_eq!(r.state, RetirementState::Failed);

    let mut other = opts();
    other.mode = RetirementMode::FailIfBusy;
    assert_eq!(
        resume(&mut r, &other, 6).err().map(|e| e.reason),
        Some("options_changed")
    );

    resume(&mut r, &opts(), 6)?;
    assert_eq!(r.state, RetirementState::Running);
    assert_eq!(next_stage(&r), Some(RetirementStage::WaitRuns));
    assert_eq!(
        status(&r, RetirementStage::Drain),
        Some(StageStatus::Done),
        "a done stage never runs again"
    );

    for st in [
        RetirementStage::WaitRuns,
        RetirementStage::ResolveDependencies,
        RetirementStage::RevokeTrust,
        RetirementStage::ForgetMachine,
    ] {
        set_stage(&mut r, st, StageStatus::Done, StageUpdate::default(), 7);
    }
    assert_eq!(r.state, RetirementState::Done);
    assert_eq!(
        abort(&mut r, 8).err().map(|e| e.reason),
        Some("already_done")
    );
    resume(&mut r, &opts(), 9)?;
    assert_eq!(r.state, RetirementState::Done);
    Ok(())
}

#[test]
fn abort_stops_waiting_and_reports_running_stage() -> Result<(), Refusal> {
    let mut r = new_record(
        "node-11",
        None,
        opts(),
        RetirementPreview::default(),
        false,
        1,
    );
    set_stage(
        &mut r,
        RetirementStage::Drain,
        StageStatus::Done,
        StageUpdate::default(),
        2,
    );
    set_stage(
        &mut r,
        RetirementStage::WaitRuns,
        StageStatus::Waiting,
        StageUpdate::default(),
        3,
    );
    assert_eq!(abort(&mut r, 4)?, None);
    assert_eq!(r.state, RetirementState::Aborted);
    let wait = r.stage(RetirementStage::WaitRuns);
    assert_eq!(wait.map(|s| s.status), Some(StageStatus::Failed));
    assert_eq!(wait.and_then(|s| s.reason.as_deref()), Some("aborted"));

    set_stage(
        &mut r,
        RetirementStage::WaitRuns,
        StageStatus::Done,
        StageUpdate::default(),
        5,
    );
    assert_eq!(r.state, RetirementState::Aborted);

    resume(&mut r, &opts(), 6)?;
    assert_eq!(r.state, RetirementState::Running);
    set_stage(
        &mut r,
        RetirementStage::ResolveDependencies,
        StageStatus::Running,
        StageUpdate::default(),
        7,
    );
    assert_eq!(
        abort(&mut r, 8)?,
        Some(RetirementStage::ResolveDependencies)
    );
    Ok(())
}

#[test]
fn preview_surfaces_all_six_orbist_blockers_and_gates_removal() {
    let preview = RetirementPreview {
        active_runs: 2,
        undelivered_reports: 1,
        unique_edits: 3,
        account_leases: 1,
        schedules: 4,
        voter_roles: 1,
    };
    let mut r = new_record("node-11", None, opts(), preview, false, 1);
    let kinds: Vec<_> = r.blockers().into_iter().map(|b| b.kind).collect();
    assert_eq!(
        kinds,
        vec![
            BlockerKind::ActiveRuns,
            BlockerKind::UndeliveredReports,
            BlockerKind::UniqueEdits,
            BlockerKind::AccountLeases,
            BlockerKind::Schedules,
            BlockerKind::VoterRoles,
        ]
    );
    assert_eq!(
        check_removal_ready(&r).err().map(|e| e.reason),
        Some("blockers_remaining")
    );

    update_preview(&mut r, RetirementPreview::default(), 2);
    assert!(!r.preview.has_blockers());
    assert!(check_removal_ready(&r).is_ok());
}

#[test]
fn emergency_revocation_is_immediate_and_independent_of_blockers() {
    let preview = RetirementPreview {
        active_runs: 1,
        unique_edits: 2,
        voter_roles: 1,
        ..RetirementPreview::default()
    };
    let r = new_record("node-11", None, opts(), preview, false, 1);
    assert!(check_removal_ready(&r).is_err());

    let receipt = emergency_revoke("node-11", "lost laptop", 2);
    assert!(receipt.immediate);
    assert_eq!(receipt.node_id, "node-11");
    assert_eq!(receipt.reason, "lost laptop");
    assert_eq!(receipt.revoked_at_ms, 2);
}

#[test]
fn wait_deadline_survives_polling_and_retry_never_interrupts_work() -> Result<(), Refusal> {
    let options = RetirementOptions {
        wait_timeout_secs: 1,
        ..opts()
    };
    let mut record = new_record(
        "worker",
        None,
        options,
        RetirementPreview {
            active_runs: 1,
            ..RetirementPreview::default()
        },
        false,
        10,
    );
    wait_runs(&mut record, 10);
    assert_eq!(record.wait_deadline_ms, Some(1010));
    wait_runs(&mut record, 1009);
    assert_eq!(record.state, RetirementState::Waiting);
    wait_runs(&mut record, 1010);
    assert_eq!(record.state, RetirementState::Failed);
    resume(&mut record, &options, 2000)?;
    wait_runs(&mut record, 2000);
    assert_eq!(record.wait_deadline_ms, Some(3000));
    assert_eq!(record.state, RetirementState::Waiting);
    assert!(check_removal_ready(&record).is_err());
    Ok(())
}
