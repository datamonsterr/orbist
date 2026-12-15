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
