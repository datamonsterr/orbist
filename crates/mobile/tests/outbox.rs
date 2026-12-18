#![cfg(unix)]

use anyhow::Result;
use orbist_mobile::outbox::{Action, Outbox, Status};

#[test]
fn queued_asks_use_composer_units() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut phone = Outbox::open(dir.path(), "work", "ios", &[7; 32])?;
    let text = "漢a😀".repeat(5000);
    phone.queue("limit", Action::Ask(text.clone()))?;
    assert!(
        phone
            .queue("over", Action::Ask(format!("{text}a")))
            .is_err()
    );
    Ok(())
}

#[test]
fn protected_history_and_pending_actions_survive_restart() -> Result<()> {
    for device in ["ios", "android"] {
        let dir = tempfile::tempdir()?;
        let open = || Outbox::open(dir.path(), "work", device, &[7; 32]);
        let mut phone = open()?;
        phone.cache(vec!["private history".into()])?;
        phone.queue("ask", Action::Ask("private ask".into()))?;
        phone.queue(
            "schedule",
            Action::Schedule {
                id: "daily".into(),
                revision: 1,
                value: "09:00".into(),
            },
        )?;
        phone.queue(
            "decision",
            Action::Decision {
                id: "card".into(),
                revision: 1,
                reply: "yes".into(),
            },
        )?;
        assert!(open().is_err());
        drop(phone);
        for file in dir.path().read_dir()? {
            let contents = std::fs::read(file?.path())?;
            assert!(!contents.windows(7).any(|window| window == b"private"));
        }
        assert!(Outbox::open(dir.path(), "work", device, &[8; 32]).is_err());
        assert!(Outbox::open(dir.path(), "other", device, &[7; 32]).is_err());
        assert!(Outbox::open(dir.path(), "work", "replacement", &[7; 32]).is_err());
        let mut phone = open()?;
        assert_eq!(phone.history(), ["private history"]);
        for id in ["ask", "schedule", "decision"] {
            assert_eq!(phone.status(id), Some(Status::Pending));
        }
        assert!(phone.queue("ask", Action::Ask("changed".into())).is_err());
    }
    Ok(())
}

use orbist_mobile::outbox::{Authority, Grants, Refusal};

#[test]
fn replay_after_lost_receipt_and_takeover_applies_once() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut phone = Outbox::open(dir.path(), "work", "ios", &[7; 32])?;
    let mut home = Authority::new("work", 1)?;
    home.enroll("ios", Grants::default())?;
    home.schedule("daily", 1, "08:00")?;
    home.decision("current", 1, 11)?;
    home.decision("expired", 1, 10)?;
    home.decision("changed", 2, 11)?;
    phone.queue("ask", Action::Ask("review".into()))?;
    phone.queue(
        "schedule",
        Action::Schedule {
            id: "daily".into(),
            revision: 1,
            value: "09:00".into(),
        },
    )?;
    for id in ["current", "expired", "changed"] {
        phone.queue(
            id,
            Action::Decision {
                id: id.into(),
                revision: 1,
                reply: "yes".into(),
            },
        )?;
    }
    let mut snapshot = Vec::new();
    assert!(
        home.replay(&mut [&mut phone], 1, 10, |next| {
            snapshot = serde_json::to_vec(next)?;
            anyhow::bail!("lost acknowledgment")
        })
        .is_err()
    );
    assert_eq!(phone.status("current"), Some(Status::Pending));
    let mut successor: Authority = serde_json::from_slice(&snapshot)?;
    successor.promote(2)?;
    assert!(
        successor
            .replay(&mut [&mut phone], 1, 11, |_| Ok(()))
            .is_err()
    );
    successor.replay(&mut [&mut phone], 2, 11, |_| Ok(()))?;
    successor.replay(&mut [&mut phone], 2, 12, |_| Ok(()))?;
    assert_eq!(successor.applied().count(), 3);
    assert_eq!(successor.schedule_value("daily"), Some("09:00"));
    for id in ["ask", "schedule", "current"] {
        assert_eq!(phone.status(id), Some(Status::Applied));
    }
    assert_eq!(
        phone.status("expired"),
        Some(Status::Refused(Refusal::Expired))
    );
    assert_eq!(
        phone.status("changed"),
        Some(Status::Refused(Refusal::Superseded))
    );
    Ok(())
}

#[test]
fn revocation_precedes_replay_and_suppresses_alerts_across_rejoin() -> Result<()> {
    let lost_dir = tempfile::tempdir()?;
    let captain_dir = tempfile::tempdir()?;
    let mut lost = Outbox::open(lost_dir.path(), "work", "lost", &[1; 32])?;
    let mut captain = Outbox::open(captain_dir.path(), "work", "captain", &[2; 32])?;
    let mut home = Authority::new("work", 1)?;
    home.enroll("lost", Grants::default())?;
    home.enroll(
        "captain",
        Grants {
            manage_devices: true,
            ..Grants::default()
        },
    )?;
    home.set_wake_supported("desk", true)?;
    lost.queue("notice", Action::NotifyOnReturn("desk".into()))?;
    home.replay(&mut [&mut lost], 1, 1, |_| Ok(()))?;
    lost.queue("ask", Action::Ask("stale".into()))?;
    captain.queue("notice", Action::NotifyOnReturn("desk".into()))?;
    captain.queue("wake", Action::Wake("desk".into()))?;
    captain.queue("unsupported", Action::Wake("other".into()))?;
    captain.queue("remove", Action::Revoke("lost".into()))?;
    assert_eq!(captain.status("remove"), Some(Status::Pending));
    home.replay(&mut [&mut lost, &mut captain], 1, 2, |_| Ok(()))?;
    assert_eq!(
        lost.status("ask"),
        Some(Status::Refused(Refusal::Unauthorized))
    );
    assert_eq!(captain.status("remove"), Some(Status::Applied));
    assert_eq!(captain.status("wake"), Some(Status::Applied));
    assert_eq!(
        captain.status("unsupported"),
        Some(Status::Refused(Refusal::WakeUnavailable))
    );
    assert_eq!(home.return_alerts("desk"), ["captain"]);
    assert_eq!(home.return_alerts("desk"), Vec::<String>::new());
    assert!(home.enroll("lost", Grants::default()).is_err());
    home.enroll("replacement", Grants::default())?;
    assert!(
        !home
            .applied()
            .any(|(_, action)| matches!(action, Action::Ask(_)))
    );
    Ok(())
}

#[test]
fn only_opted_in_phone_can_confirm_exact_unexpired_device_once() -> Result<()> {
    let mut home = Authority::new("work", 1)?;
    home.enroll("ordinary", Grants::default())?;
    home.enroll(
        "captain",
        Grants {
            approve_role: Some("worker".into()),
            ..Grants::default()
        },
    )?;
    let request = home.challenge("device-key", "worker", "desk", 20)?;
    assert!(home.approve("ordinary", &request, true, 10).is_err());
    assert!(home.approve("captain", &request, false, 10).is_err());
    let mut changed = request.clone();
    changed.public_key = "another".into();
    assert!(home.approve("captain", &changed, true, 10).is_err());
    let mut changed = request.clone();
    changed.target = "other".into();
    assert!(home.approve("captain", &changed, true, 10).is_err());
    let mut changed = request.clone();
    changed.workspace = "other".into();
    assert!(home.approve("captain", &changed, true, 10).is_err());
    let elevated = home.challenge("device-key", "owner", "desk", 20)?;
    assert!(home.approve("captain", &elevated, true, 10).is_err());
    let expired = home.challenge("device-key", "worker", "other", 10)?;
    assert!(home.approve("captain", &expired, true, 10).is_err());
    home.approve("captain", &request, true, 10)?;
    let mut successor: Authority = serde_json::from_slice(&serde_json::to_vec(&home)?)?;
    assert!(successor.approve("captain", &request, true, 11).is_err());
    Ok(())
}

#[test]
fn device_approval_and_key_wrapping_commit_together() -> Result<()> {
    let mut home = Authority::new("work", 1)?;
    home.enroll(
        "captain",
        Grants {
            approve_role: Some("worker".into()),
            ..Grants::default()
        },
    )?;
    let request = home.challenge("device-key", "worker", "desk", 20)?;
    let failed: Result<()> = home.approve_with("captain", &request, true, 10, |_| {
        anyhow::bail!("vault unavailable")
    });
    assert!(failed.is_err());
    let mut wrapped = 0;
    assert!(
        home.approve_with("ordinary", &request, true, 10, |_| {
            wrapped += 1;
            Ok(())
        })
        .is_err()
    );
    assert!(
        home.approve_with("captain", &request, false, 10, |_| {
            wrapped += 1;
            Ok(())
        })
        .is_err()
    );
    assert_eq!(wrapped, 0);
    let key = home.approve_with("captain", &request, true, 10, |challenge| {
        wrapped += 1;
        Ok(challenge.public_key.clone())
    })?;
    assert_eq!((key.as_str(), wrapped), ("device-key", 1));
    assert!(
        home.approve_with("captain", &request, true, 11, |_| {
            wrapped += 1;
            Ok(())
        })
        .is_err()
    );
    assert_eq!(wrapped, 1);
    Ok(())
}
