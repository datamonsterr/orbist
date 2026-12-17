use orbist_cloud::*;
type Test = Result<(), Box<dyn std::error::Error>>;

struct Fake {
    email: String,
    expires: u64,
}
impl OidcClient for Fake {
    fn authenticate(&self, issuer: Issuer, nonce: &[u8; 32]) -> Result<Claims, Reason> {
        Ok(Claims {
            issuer,
            subject: "unchanged".into(),
            login: None,
            email: self.email.clone(),
            audience: "orbist".into(),
            nonce: *nonce,
            expires: self.expires,
        })
    }
    fn discover(&self, _: &Subject) -> Result<Vec<Id>, Reason> {
        Ok(vec![Id::new(2)?, Id::new(3)?])
    }
}

#[test]
fn distinct_subjects() -> Test {
    let mut idp = Fake {
        email: "same@example.invalid".into(),
        expires: 20,
    };
    let mut profile = Profile::default();
    assert!(profile.prompt(false));
    assert!(profile.sign_in(SignIn::Skip, &idp, "orbist", 1)?.is_none());
    let mut profile: Profile = serde_json::from_slice(&serde_json::to_vec(&profile)?)?;
    assert!(!profile.prompt(false));
    assert!(profile.prompt(true));
    let mut login = |issuer, provider: &Fake| {
        profile
            .sign_in(SignIn::Provider(issuer), provider, "orbist", 1)?
            .ok_or(Reason::Denied)
    };
    let github = login(Issuer::GitHub, &idp)?;
    assert_eq!(github.locked.len(), 2);
    assert_ne!(github.subject, login(Issuer::Google, &idp)?.subject);
    idp.email = "new@example.invalid".into();
    assert_eq!(github.subject, login(Issuer::GitHub, &idp)?.subject);
    idp.expires = 1;
    assert!(login(Issuer::GitHub, &idp).is_err());
    Ok(())
}

#[test]
fn unknown_envelope() -> Test {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("marks");
    let kit = PrivateKey::generate();
    let owner = Custody::new(Id::default(), kit.public());
    let pin = owner.pin();
    let first = owner.seal(1, 0, b"one")?;
    let second = owner.seal(2, 1, b"two")?;
    let mut marks = HighWater::open(&path)?;
    assert_eq!(&*marks.accept(pin, &kit, &first)?, b"one");
    assert_eq!(&*marks.accept(pin, &kit, &second)?, b"two");
    drop(marks);
    let mut marks = HighWater::open(&path)?;
    assert!(marks.accept(pin, &kit, &first).is_err());
    let mut bad = second.clone();
    bad[0] = 99;
    assert!(matches!(
        marks.accept(pin, &kit, &bad),
        Err(Reason::Incompatible)
    ));
    bad[1..5].copy_from_slice(&u32::MAX.to_be_bytes());
    bad[0] = second[0];
    assert!(marks.accept(pin, &kit, &bad).is_err());
    assert!(
        marks
            .accept(pin, &kit, &second[..second.len() - 1])
            .is_err()
    );
    assert_eq!(&*marks.accept(pin, &kit, &second)?, b"two");
    Ok(())
}

#[test]
fn retain_verified() -> Test {
    let dir = tempfile::tempdir()?;
    let store = Store::create(
        &dir.path().join("cloud"),
        Destination::default(),
        Id::default(),
    )?;
    for n in 1..=4 {
        let op = Id::new(n)?;
        store.write(1, op, &[1, 2, 3])?;
        if n != 4 {
            store.confirm_copy(op, &[1, 2, 3])?;
        }
    }
    let read = store.pin_copy(Id::new(1)?)?;
    assert_eq!(store.retain_verified(1)?, 1);
    assert!(store.read(Id::new(2)?).is_err());
    for n in [1, 3, 4] {
        assert_eq!(store.read(Id::new(n)?)?, [1, 2, 3]);
    }
    drop(read);
    assert_eq!(store.retain_verified(0)?, 1);
    assert!(store.read(Id::new(1)?).is_err());
    assert!(store.read(Id::new(3)?).is_ok());
    assert!(store.confirm_copy(Id::new(4)?, &[0]).is_err());
    let target = Store::stage(
        &dir.path().join("target"),
        Destination {
            instance: Id::new(2)?,
            ..Destination::default()
        },
        Id::default(),
    )?;
    let plan = store.plan(&target, Id::new(9)?)?;
    store.advance(&target, &plan, &plan, &Access::default(), &mut Direct)?;
    assert!(store.retain_verified(1).is_err());
    Ok(())
}

#[test]
fn local_state_key_is_independent_of_the_signer() -> Test {
    let kit = PrivateKey::generate();
    let owner = Custody::new(Id::default(), kit.public());
    let record = owner.protect_local(b"pending state")?;
    let reopened = Custody::from_vault(owner.pin(), &owner.vault_record()?)?;
    assert_eq!(&*reopened.read_local(&record)?, b"pending state");
    let exported = Custody::from_vault(owner.pin(), &owner.reader_record()?)?;
    assert_eq!(exported.read_local(&record), Err(Reason::Corrupt));
    let again = owner.protect_local(b"pending state")?;
    assert_ne!(record, again);
    assert!(
        !owner
            .vault_record()?
            .windows(13)
            .any(|w| w == b"pending state")
    );
    Ok(())
}

#[test]
fn legacy_local_state_migrates_without_loss() -> Test {
    let kit = PrivateKey::generate();
    let owner = Custody::new(Id::default(), kit.public());
    let saved = owner.legacy_protect_local(b"saved before the upgrade")?;
    let mut upgraded = Custody::from_vault(owner.pin(), &owner.legacy_vault_record()?)?;
    assert!(upgraded.migrating());
    let (plain, migrated) = upgraded.open_local(&saved)?;
    assert!(migrated);
    assert_eq!(&*plain, b"saved before the upgrade");
    let reloaded = Custody::from_vault(owner.pin(), &upgraded.vault_record()?)?;
    assert!(reloaded.migrating());
    assert_eq!(&*reloaded.read_local(&saved)?, &*plain);
    let fresh = upgraded.protect_local(&plain)?;
    let (again, migrated) = upgraded.open_local(&fresh)?;
    assert!(!migrated);
    assert_eq!(&*again, &*plain);
    upgraded.retire_legacy();
    assert!(!upgraded.migrating());
    assert_eq!(upgraded.read_local(&saved), Err(Reason::Corrupt));
    assert_eq!(&*upgraded.read_local(&fresh)?, &*plain);
    let settled = Custody::from_vault(owner.pin(), &upgraded.vault_record()?)?;
    assert!(!settled.migrating());
    assert_eq!(&*settled.read_local(&fresh)?, &*plain);
    assert_eq!(settled.read_local(&saved), Err(Reason::Corrupt));
    Ok(())
}

#[test]
fn only_writer_devices_sign() -> Test {
    let kit = PrivateKey::generate();
    let writer = PrivateKey::generate();
    let reader = PrivateKey::generate();
    let mut owner = Custody::new(Id::default(), kit.public());
    owner.authorize(reader.public())?;
    owner.authorize_writer(writer.public())?;
    let pin = owner.pin();
    let record = owner.reader_record()?;
    let mut holder = Custody::from_vault(pin, &record)?;
    assert!(!holder.can_sign());
    assert_eq!(holder.seal(1, 0, b"forged"), Err(Reason::Denied));
    assert_eq!(holder.signer_grant(writer.public()), Err(Reason::Denied));
    assert_eq!(
        holder.authorize_writer(reader.public()),
        Err(Reason::Denied)
    );
    let grant = owner.signer_grant(writer.public())?;
    assert_eq!(holder.accept_signer(&reader, &grant), Err(Reason::Denied));
    assert!(!holder.can_sign());
    assert_eq!(owner.signer_grant(reader.public()), Err(Reason::Denied));
    let mut allowed = Custody::from_vault(pin, &record)?;
    allowed.accept_signer(&writer, &grant)?;
    let copy = allowed.seal(1, 0, b"from a writer")?;
    let dir = tempfile::tempdir()?;
    let mut marks = HighWater::open(&dir.path().join("marks"))?;
    assert_eq!(&*marks.accept(pin, &reader, &copy)?, b"from a writer");
    let stranger = Custody::new(Id::default(), kit.public());
    let forged = stranger.seal(1, 0, b"forged")?;
    assert!(pin.open(&kit, 1, &forged).is_err());
    let mut other = Custody::new(Id::default(), kit.public());
    other.authorize_writer(writer.public())?;
    let mut wrong = Custody::from_vault(pin, &record)?;
    assert_eq!(
        wrong.accept_signer(&writer, &other.signer_grant(writer.public())?),
        Err(Reason::Denied)
    );
    assert!(!wrong.can_sign());
    owner.revoke(writer.public())?;
    assert_eq!(owner.signer_grant(writer.public()), Err(Reason::Denied));
    Ok(())
}

#[test]
fn high_water_blocks_rollback_and_substitution() -> Test {
    let dir = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let owner = Custody::new(Id::default(), kit.public());
    let pin = owner.pin();
    let copies = [
        owner.seal(1, 0, b"one")?,
        owner.seal(2, 1, b"two")?,
        owner.seal(3, 2, b"three")?,
    ];
    let mut marks = HighWater::open(&dir.path().join("marks"))?;
    marks.record(pin, &copies[1])?;
    assert_eq!(marks.check(pin, &copies[0]), Err(Reason::Stale));
    assert_eq!(marks.check(pin, &copies[1]), Ok(()));
    assert_eq!(marks.check(pin, &copies[2]), Ok(()));
    assert_eq!(
        marks.restore(pin, &kit, &copies[0]).map(|_| ()),
        Err(Reason::Stale)
    );
    assert_eq!(&*marks.restore(pin, &kit, &copies[2])?, b"three");
    assert_eq!(marks.record(pin, &copies[1]), Err(Reason::Stale));
    let twin = owner.seal(3, 2, b"three")?;
    assert_eq!(marks.check(pin, &twin), Err(Reason::Stale));
    Ok(())
}

#[test]
fn identity_claims_are_checked_branch_by_branch() -> Test {
    struct Scripted(fn(&mut Claims, &[u8; 32]));
    impl OidcClient for Scripted {
        fn authenticate(&self, issuer: Issuer, nonce: &[u8; 32]) -> Result<Claims, Reason> {
            let mut claims = Claims {
                issuer,
                subject: "subject".into(),
                login: None,
                email: String::new(),
                audience: "orbist".into(),
                nonce: *nonce,
                expires: 10,
            };
            (self.0)(&mut claims, nonce);
            Ok(claims)
        }
        fn discover(&self, _: &Subject) -> Result<Vec<Id>, Reason> {
            Ok(vec![])
        }
    }
    let attempt = |script: fn(&mut Claims, &[u8; 32]), audience: &str, now: u64| {
        Profile::default().sign_in(
            SignIn::Provider(Issuer::Google),
            &Scripted(script),
            audience,
            now,
        )
    };
    assert!(attempt(|_, _| {}, "orbist", 5)?.is_some());
    let denied = Err(Reason::Denied);
    assert_eq!(
        attempt(|c, _| c.nonce = [0; 32], "orbist", 5).map(|_| ()),
        denied
    );
    assert_eq!(
        attempt(|c, n| c.nonce = [n[0] ^ 1; 32], "orbist", 5).map(|_| ()),
        denied
    );
    assert_eq!(
        attempt(|c, _| c.audience = "other".into(), "orbist", 5).map(|_| ()),
        denied
    );
    assert_eq!(attempt(|_, _| {}, "", 5).map(|_| ()), denied);
    assert_eq!(
        attempt(|c, _| c.audience.clear(), "", 5).map(|_| ()),
        denied
    );
    assert_eq!(
        attempt(|c, _| c.issuer = Issuer::GitHub, "orbist", 5).map(|_| ()),
        denied
    );
    assert_eq!(attempt(|_, _| {}, "orbist", 10).map(|_| ()), denied);
    assert_eq!(
        attempt(|c, _| c.subject = "  ".into(), "orbist", 5).map(|_| ()),
        denied
    );
    assert_eq!(
        attempt(|c, _| c.subject = "x".repeat(256), "orbist", 5).map(|_| ()),
        denied
    );
    assert!(attempt(|c, _| c.subject = "x".repeat(255), "orbist", 5)?.is_some());
    Ok(())
}

#[test]
fn revoked_writer_cannot_sign_after_the_epoch() -> Test {
    let dir = tempfile::tempdir()?;
    let kit = PrivateKey::generate();
    let (alice, bob, reader) = (
        PrivateKey::generate(),
        PrivateKey::generate(),
        PrivateKey::generate(),
    );
    let mut owner = Custody::new(Id::default(), kit.public());
    owner.authorize(reader.public())?;
    owner.authorize_writer(alice.public())?;
    owner.authorize_writer(bob.public())?;
    let pin = owner.pin();
    let record = owner.reader_record()?;
    let mut revoked = Custody::from_vault(pin, &record)?;
    revoked.accept_signer(&alice, &owner.signer_grant(alice.public())?)?;
    let mut remaining = Custody::from_vault(pin, &record)?;
    remaining.accept_signer(&bob, &owner.signer_grant(bob.public())?)?;
    let mut marks = HighWater::open(&dir.path().join("marks"))?;
    let first = revoked.seal(1, 0, b"before")?;
    assert_eq!(&*marks.accept(pin, &reader, &first)?, b"before");

    owner.revoke(alice.public())?;
    assert_eq!(owner.pin(), pin);
    assert_eq!(owner.signer_grant(alice.public()), Err(Reason::Denied));
    assert_eq!(owner.rekey_grant(alice.public()), Err(Reason::Denied));
    let stale_signer = owner.rekey_grant(bob.public())?;
    assert_eq!(
        revoked.accept_rekey(&alice, &stale_signer),
        Err(Reason::Locked)
    );
    remaining.accept_rekey(&bob, &stale_signer)?;
    assert!(remaining.can_sign());
    assert_eq!(remaining.epoch(), 2);

    let next = remaining.seal(2, 1, b"after")?;
    assert_eq!(&*marks.accept(pin, &reader, &next)?, b"after");

    let forged = revoked.seal(3, 2, b"late")?;
    assert_eq!(
        marks.accept(pin, &reader, &forged).map(|_| ()),
        Err(Reason::Stale)
    );
    assert_eq!(marks.check(pin, &forged), Err(Reason::Stale));
    revoked.revoke(bob.public())?;
    let evil = revoked.seal(3, 2, b"fork")?;
    assert_eq!(marks.check(pin, &evil), Err(Reason::Stale));
    assert_eq!(
        marks.restore(pin, &kit, &evil).map(|_| ()),
        Err(Reason::Stale)
    );

    let more = remaining.seal(3, 2, b"more")?;
    assert_eq!(&*marks.restore(pin, &kit, &more)?, b"more");

    let saved = Custody::from_vault(pin, &remaining.vault_record()?)?;
    assert_eq!(saved.epoch(), 2);
    assert_eq!(saved.pin(), pin);
    let again = saved.seal(3, 2, b"reload")?;
    assert_eq!(pin.revision(&again)?, 3);
    Ok(())
}

#[test]
fn rotation_chain_cannot_be_forged_or_replayed() -> Test {
    let kit = PrivateKey::generate();
    let writer = PrivateKey::generate();
    let mut owner = Custody::new(Id::default(), kit.public());
    owner.authorize_writer(writer.public())?;
    let pin = owner.pin();
    let before = owner.seal(1, 0, b"one")?;
    owner.revoke(writer.public())?;
    let after = owner.seal(2, 1, b"two")?;
    assert_eq!(pin.open(&kit, 1, &before)?.as_slice(), b"one");
    assert_eq!(pin.open(&kit, 2, &after)?.as_slice(), b"two");
    let mut tampered = after.clone();
    let at = tampered
        .windows(8)
        .position(|w| w == b"rotation")
        .unwrap_or(0);
    tampered[at + 10] ^= 1;
    assert!(pin.open(&kit, 2, &tampered).is_err());
    let other = Custody::new(Id::default(), kit.public());
    assert!(other.pin().open(&kit, 2, &after).is_err());
    Ok(())
}
