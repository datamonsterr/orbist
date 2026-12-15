#![cfg(unix)]

use anyhow::Result;
use orbist_mobile::outbox::{Action, Outbox, Status};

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
