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
