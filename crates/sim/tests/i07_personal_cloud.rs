#![cfg(unix)]

use anyhow::Result;
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair};
use orbist_engine::execution::login;
use orbist_headless::access::{Flow, RemoteLogin};
use orbist_mobile::outbox::*;
use orbist_store::Store;

fn trusted() -> Grants {
    Grants {
        approve_role: Some("Worker".into()),
        manage_devices: true,
        ..Grants::default()
    }
}

#[test]
fn phone_decisions() -> Result<()> {
    for (primary, secondary) in [("ios", "android"), ("android", "ios")] {
        let a = tempfile::tempdir()?;
        let b = tempfile::tempdir()?;
        let mut trusted_phone = Outbox::open(a.path(), "work", primary, &[1; 32])?;
        let mut ordinary = Outbox::open(b.path(), "work", secondary, &[2; 32])?;
        let mut home = Authority::new("work", 1)?;
        home.enroll(primary, trusted())?;
        home.enroll(
            secondary,
            Grants {
                read_only: true,
                ..Grants::default()
            },
        )?;
        let request = home.challenge("key", "Worker", "new", 10)?;
        assert!(home.approve(secondary, &request, true, 1).is_err());
        home.approve(primary, &request, true, 2)?;
        assert!(home.approve(primary, &request, true, 3).is_err());
        home.decision("run", 1, 10)?;
        for phone in [&mut ordinary, &mut trusted_phone] {
            phone.queue(
                "reply",
                Action::Decision {
                    id: "run".into(),
                    revision: 1,
                    reply: "yes".into(),
                },
            )?;
            assert_eq!(phone.status("reply"), Some(Status::Pending));
        }
        for now in [5, 6] {
            home.replay(&mut [&mut ordinary, &mut trusted_phone], 1, now, |_| Ok(()))?;
            assert_eq!(
                home.applied().map(|(id, _)| id).collect::<Vec<_>>(),
                [primary]
            );
            assert_eq!(trusted_phone.status("reply"), Some(Status::Applied));
            assert_eq!(
                ordinary.status("reply"),
                Some(Status::Refused(Refusal::Unauthorized))
            );
        }
    }
    Ok(())
}

#[test]
fn path_grants() -> Result<()> {
    let screen = Ed25519KeyPair::from_seed_unchecked(&[7; 32])?;
    let mut authority = Authority::new("work", 1)?;
    authority.enroll("phone", trusted())?;
    let dir = tempfile::tempdir()?;
    let mut target = Store::open(&dir.path().join("target"))?;
    for path in [
        "direct",
        "relay",
        "authorized-ssh",
        "tailscale-system",
        "tailscale-built-in",
    ] {
        authority.set_grants("phone", trusted())?;
        let flow = RemoteLogin::new(
            Flow::Device,
            "provider",
            path,
            "target",
            screen.public_key().as_ref(),
            20,
        )?;
        let challenge = flow.challenge()?;
        let request = authority.challenge(
            &orbist_engine::work::spec_digest(&serde_json::to_string(&challenge)?),
            "Worker",
            "target",
            10,
        )?;
        let proof = screen.sign(&challenge);
        authority.set_grants("phone", Grants::default())?;
        let delivered: Challenge = serde_json::from_slice(&serde_json::to_vec(&request)?)?;
        assert!(authority.approve("phone", &delivered, true, 4).is_err());
        assert!(login(&target, path)?.is_none());
        authority.set_grants("phone", trusted())?;
        authority.approve("phone", &delivered, true, 5)?;
        assert_eq!(
            flow.complete(&mut target, path, "target", proof.as_ref(), 6)?
                .holder,
            "target"
        );
    }
    Ok(())
}

#[test]
fn removed_rejoin() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let mut old = Outbox::open(dir.path(), "work", "phone", &[4; 32])?;
    let mut home = Authority::new("work", 1)?;
    home.enroll("phone", trusted())?;
    home.enroll("admin", trusted())?;
    old.queue("alert", Action::NotifyOnReturn("host".into()))?;
    home.replay(&mut [&mut old], 1, 1, |_| Ok(()))?;
    old.queue("stale", Action::Ask("build".into()))?;
    let mut next: Authority = serde_json::from_slice(&serde_json::to_vec(&home)?)?;
    next.promote(2)?;
    next.revoke("phone");
    assert!(next.enroll("phone", trusted()).is_err());
    let invite = next.challenge("new-key", "Worker", "replacement", 10)?;
    next.approve("admin", &invite, true, 2)?;
    next.enroll("replacement", Grants::default())?;
    let new = tempfile::tempdir()?;
    let mut fresh = Outbox::open(new.path(), "work", "replacement", &[5; 32])?;
    next.replay(&mut [&mut old, &mut fresh], 2, 3, |_| Ok(()))?;
    assert_eq!(
        old.status("stale"),
        Some(Status::Refused(Refusal::Unauthorized))
    );
    assert!(fresh.status("stale").is_none());
    assert_eq!(next.return_alerts("host"), Vec::<String>::new());
    let request = next.challenge("peer", "Worker", "peer", 9)?;
    for id in ["phone", "replacement"] {
        assert!(next.approve(id, &request, true, 4).is_err());
    }
    next.set_grants("replacement", trusted())?;
    next.approve("replacement", &request, true, 5)?;
    fresh.queue("notify", Action::NotifyOnReturn("host".into()))?;
    next.replay(&mut [&mut fresh], 2, 6, |_| Ok(()))?;
    assert_eq!(next.return_alerts("host"), ["replacement"]);
    Ok(())
}
