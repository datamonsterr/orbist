mod support;

use base64::{Engine, engine::general_purpose::STANDARD};
use orbist_cloud::*;
use serde_json::json;
use std::sync::Arc;
use support::{Seen, http, https, json as reply};

type Test = Result<(), Box<dyn std::error::Error>>;

fn ctx(operation: u64, authority: u64, expected: u64) -> Result<Context, Reason> {
    Ok(Context {
        workspace: Id::new(1)?,
        operation: Id::new(operation)?,
        authority,
        expected,
        grant: Id::new(77)?,
        deadline: 1_000,
    })
}

fn secrets(entries: &[(&str, &str)]) -> Result<Arc<MemorySecrets>, Reason> {
    let vault = MemorySecrets::default();
    for (name, value) in entries {
        vault.set(name, value)?;
    }
    Ok(Arc::new(vault))
}

#[test]
fn local_provider_data_plane() -> Test {
    let dir = tempfile::tempdir()?;
    let local = Local::open(dir.path(), Id::new(1)?)?;
    assert_eq!(local.head(&ctx(1, 1, 0)?)?, None);

    let chunk = SealedChunk::new(b"sealed chunk one".to_vec())?;
    assert_eq!(local.put(&ctx(10, 1, 0)?, &chunk)?, chunk.digest());
    assert_eq!(local.put(&ctx(10, 1, 0)?, &chunk)?, chunk.digest());
    assert_eq!(local.get(&ctx(1, 1, 0)?, chunk.digest())?, chunk);
    assert_eq!(
        local.get(&ctx(1, 1, 0)?, [9; 32]).unwrap_err(),
        Reason::Unavailable
    );

    let manifest = SealedManifest::new(1, vec![chunk.digest()], b"manifest one".to_vec())?;
    let copy = local.publish(&ctx(11, 1, 0)?, &manifest)?;
    assert_eq!(copy.revision, 1);
    assert_eq!(copy.manifest, manifest.digest());
    assert_eq!(copy.destination, local.destination());
    assert_eq!(local.publish(&ctx(11, 1, 0)?, &manifest)?.revision, 1);
    assert_eq!(
        local.head(&ctx(1, 1, 1)?)?.map(|c| c.manifest),
        Some(copy.manifest)
    );

    let stale = SealedManifest::new(2, vec![], b"manifest two".to_vec())?;
    assert_eq!(
        local.publish(&ctx(12, 1, 0)?, &stale).unwrap_err(),
        Reason::Stale
    );
    let missing = SealedManifest::new(2, vec![[7; 32]], b"manifest two".to_vec())?;
    assert_eq!(
        local.publish(&ctx(12, 1, 1)?, &missing).unwrap_err(),
        Reason::Corrupt
    );
    let second = SealedManifest::new(2, vec![], b"manifest two".to_vec())?;
    local.publish(&ctx(12, 1, 1)?, &second)?;

    let freeze = local.transition(&ctx(20, 1, 2)?, &Transition::Freeze)?;
    assert_eq!(freeze.digest, Transition::Freeze.input());
    assert_eq!(
        local.transition(&ctx(20, 1, 2)?, &Transition::Freeze)?,
        freeze
    );
    assert_eq!(local.receipt(&ctx(20, 1, 2)?)?, Some(freeze));
    assert_eq!(local.receipt(&ctx(99, 1, 2)?)?, None);
    assert_eq!(
        local
            .put(&ctx(13, 1, 2)?, &SealedChunk::new(b"late".to_vec())?)
            .unwrap_err(),
        Reason::Stale
    );
    assert_eq!(
        local
            .transition(&ctx(20, 1, 2)?, &Transition::Fence)
            .unwrap_err(),
        Reason::Conflict
    );
    assert_eq!(
        local
            .transition(&ctx(21, 1, 2)?, &Transition::Activate([3; 32]))
            .unwrap_err(),
        Reason::Corrupt
    );
    local.transition(&ctx(22, 1, 2)?, &Transition::Fence)?;
    assert_eq!(
        local
            .transition(&ctx(23, 1, 2)?, &Transition::Resume(second.digest()))
            .unwrap_err(),
        Reason::Stale
    );
    local.transition(&ctx(24, 2, 2)?, &Transition::Activate(second.digest()))?;
    local.put(
        &ctx(25, 2, 2)?,
        &SealedChunk::new(b"after activation".to_vec())?,
    )?;

    let usage = local.prune(
        &ctx(30, 2, 2)?,
        &ApprovedPrune {
            consent: Id::new(5)?,
            keep: 1,
        },
    )?;
    assert_eq!(usage.resource, Resource::Storage);
    assert!(usage.used > 0);
    assert_eq!(local.inspect(&ctx(1, 2, 2)?)?.len(), Capability::ALL.len());
    assert_eq!(
        Local::default().head(&ctx(1, 1, 0)?).unwrap_err(),
        Reason::Unavailable
    );
    Ok(())
}

fn managed_script(storage_used: u64) -> support::Script {
    Box::new(
        move |seen: &Seen| match (seen.method.as_str(), seen.path.as_str()) {
            ("GET", "/v1/offers") => reply(
                200,
                &json!([{
                    "capability": "Sync",
                    "scopes": ["Session"],
                    "limits": [{"resource": "Storage", "used": storage_used, "limit": 100_000_000u64, "reset": null}],
                    "status": null
                }, {
                    "capability": "Relay",
                    "scopes": ["Session"],
                    "limits": [],
                    "status": "FairUse"
                }]),
            ),
            ("PUT", path) => {
                let digest = path.rsplit('/').next().unwrap_or_default();
                reply(200, &json!({"digest": digest}))
            }
            ("POST", "/v1/workspaces/1/publish") => {
                let body = seen.json();
                let sealed = STANDARD.decode(body["sealed"].as_str().unwrap_or_default());
                reply(
                    200,
                    &json!({
                        "revision": body["revision"],
                        "manifest": hex(&digest(&sealed.unwrap_or_default())),
                        "confirmed_at": 55
                    }),
                )
            }
            ("POST", "/v1/workspaces/1/transition") => {
                let body = seen.json();
                let mut pre = body["step"]
                    .as_str()
                    .unwrap_or_default()
                    .as_bytes()
                    .to_vec();
                if let Some(proof) = body["proof"].as_str() {
                    pre.extend(unhex(proof).unwrap_or_default());
                }
                reply(200, &json!({"epoch": 1, "digest": hex(&digest(&pre))}))
            }
            ("GET", "/v1/workspaces/1/receipts/7") => {
                reply(200, &json!({"epoch": 1, "digest": hex(&[4; 32])}))
            }
            ("POST", "/v1/workspaces/1/prune") => reply(
                200,
                &json!({"resource": "Storage", "used": 12, "limit": 100_000_000u64, "reset": null}),
            ),
            _ => (404, vec![]),
        },
    )
}

#[test]
fn managed_adapter_requests() -> Test {
    let (server, base) = http(managed_script(1000));
    let vault = secrets(&[("session", "s3cr3t")])?;
    let managed =
        OrbistManaged::connect(Id::new(2)?, Box::new(Https::new(&base)?), vault, "session");

    let offers = managed.inspect(&ctx(7, 1, 0)?)?;
    assert_eq!(offers.len(), 2);
    assert_eq!(offers[0].limits[0].used, 1000);
    assert_eq!(offers[1].status, Err(Reason::FairUse));
    assert_eq!(managed.head(&ctx(7, 1, 0)?)?, None);

    let chunk = SealedChunk::new(b"managed chunk".to_vec())?;
    assert_eq!(managed.put(&ctx(7, 1, 0)?, &chunk)?, chunk.digest());
    let manifest = SealedManifest::new(1, vec![chunk.digest()], b"managed manifest".to_vec())?;
    let copy = managed.publish(&ctx(8, 1, 0)?, &manifest)?;
    assert_eq!((copy.revision, copy.confirmed_at), (1, 55));
    assert_eq!(copy.destination, managed.destination());
    let proof = [6; 32];
    let receipt = managed.transition(&ctx(9, 1, 1)?, &Transition::Activate(proof))?;
    assert_eq!(receipt.digest, Transition::Activate(proof).input());
    assert_eq!(
        managed.receipt(&ctx(7, 1, 1)?)?.map(|r| r.digest),
        Some([4; 32])
    );
    let usage = managed.prune(
        &ctx(10, 1, 1)?,
        &ApprovedPrune {
            consent: Id::new(9)?,
            keep: 2,
        },
    )?;
    assert_eq!(usage.used, 12);

    let seen = server.requests();
    let calls: Vec<_> = seen
        .iter()
        .map(|s| format!("{} {}", s.method, s.path))
        .collect();
    let digest_path = format!("PUT /v1/workspaces/1/chunks/{}", hex(&chunk.digest()));
    assert_eq!(
        calls,
        [
            "GET /v1/offers",
            "GET /v1/workspaces/1/head",
            digest_path.as_str(),
            "POST /v1/workspaces/1/publish",
            "POST /v1/workspaces/1/transition",
            "GET /v1/workspaces/1/receipts/7",
            "POST /v1/workspaces/1/prune",
        ]
    );
    for request in &seen {
        assert_eq!(request.header("authorization"), Some("Bearer s3cr3t"));
        assert_eq!(request.header("x-orbist-epoch"), Some("1"));
        assert_eq!(request.header("x-orbist-grant"), Some("77"));
        assert_eq!(request.header("x-orbist-deadline"), Some("1000"));
    }
    assert_eq!(seen[0].header("x-orbist-operation"), Some("7"));
    assert_eq!(seen[2].body, chunk.bytes());
    assert_eq!(
        seen[2].header("content-type"),
        Some("application/octet-stream")
    );
    let published = seen[3].json();
    assert_eq!(published["revision"], 1);
    assert_eq!(published["chunks"], json!([hex(&chunk.digest())]));
    assert_eq!(published["sealed"], STANDARD.encode(b"managed manifest"));
    assert_eq!(seen[3].header("x-orbist-expected"), Some("0"));
    assert_eq!(
        seen[4].json(),
        json!({"step": "activate", "proof": hex(&proof)})
    );
    assert_eq!(seen[6].json(), json!({"keep": 2, "consent": 9}));
    Ok(())
}

#[test]
fn managed_adapter_refusals() -> Test {
    let (server, base) = http(managed_script(99_999_999));
    let vault = secrets(&[("session", "s3cr3t")])?;
    let mut managed = OrbistManaged::connect(
        Id::new(2)?,
        Box::new(Https::new(&base)?),
        vault.clone(),
        "session",
    );
    managed.sync_limits(&ctx(7, 1, 0)?)?;
    let before = server.requests().len();
    let chunk = SealedChunk::new(b"two".to_vec())?;
    assert_eq!(
        managed.put(&ctx(7, 1, 0)?, &chunk).unwrap_err(),
        Reason::Full(Resource::Storage)
    );
    let manifest = SealedManifest::new(1, vec![], b"two".to_vec())?;
    assert_eq!(
        managed.publish(&ctx(7, 1, 0)?, &manifest).unwrap_err(),
        Reason::Full(Resource::Storage)
    );
    assert_eq!(server.requests().len(), before);
    managed.put(&ctx(7, 1, 0)?, &SealedChunk::new(b"x".to_vec())?)?;

    let missing = OrbistManaged::connect(
        Id::new(2)?,
        Box::new(Https::new(&base)?),
        secrets(&[])?,
        "session",
    );
    let before = server.requests().len();
    assert_eq!(missing.head(&ctx(7, 1, 0)?).unwrap_err(), Reason::Denied);
    assert_eq!(server.requests().len(), before);

    let (_forged, forged_base) = http(Box::new(|seen: &Seen| match seen.method.as_str() {
        "PUT" => reply(200, &json!({"digest": hex(&[1; 32])})),
        _ => (402, vec![]),
    }));
    let forged = OrbistManaged::connect(
        Id::new(2)?,
        Box::new(Https::new(&forged_base)?),
        vault.clone(),
        "session",
    );
    assert_eq!(
        forged.put(&ctx(7, 1, 0)?, &chunk).unwrap_err(),
        Reason::Corrupt
    );
    assert_eq!(forged.head(&ctx(7, 1, 0)?).unwrap_err(), Reason::Paid);

    for (code, expected) in [
        (401, Reason::Denied),
        (409, Reason::Conflict),
        (423, Reason::Locked),
        (429, Reason::FairUse),
        (503, Reason::Unavailable),
    ] {
        let (_server, base) = http(Box::new(move |_: &Seen| (code, vec![])));
        let client = OrbistManaged::connect(
            Id::new(2)?,
            Box::new(Https::new(&base)?),
            vault.clone(),
            "session",
        );
        assert_eq!(client.head(&ctx(7, 1, 0)?).unwrap_err(), expected);
    }

    let closed = std::net::TcpListener::bind("127.0.0.1:0")?;
    let address = closed.local_addr()?;
    drop(closed);
    let offline = OrbistManaged::connect(
        Id::new(2)?,
        Box::new(Https::new(&format!("http://{address}"))?),
        vault,
        "session",
    );
    assert_eq!(offline.head(&ctx(7, 1, 0)?).unwrap_err(), Reason::Offline);
    assert!(Https::new("http://example.com").is_err());
    assert!(Https::new("ftp://example.com").is_err());
    Ok(())
}

#[test]
fn managed_adapter_over_tls() -> Test {
    let (server, base, pem) = https(managed_script(0));
    let vault = secrets(&[("session", "tls-session")])?;
    let managed = OrbistManaged::connect(
        Id::new(2)?,
        Box::new(Https::trusting(&base, &pem)?),
        vault.clone(),
        "session",
    );
    assert_eq!(managed.head(&ctx(7, 1, 0)?)?, None);
    let seen = server.requests();
    assert_eq!(seen[0].header("authorization"), Some("Bearer tls-session"));

    let untrusted =
        OrbistManaged::connect(Id::new(2)?, Box::new(Https::new(&base)?), vault, "session");
    assert_eq!(untrusted.head(&ctx(7, 1, 0)?).unwrap_err(), Reason::Offline);
    Ok(())
}

#[test]
fn directory_secrets_require_private_files() -> Test {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("token");
    std::fs::write(&path, "value\n")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644))?;
        let vault = DirSecrets::new(dir.path().to_owned());
        assert_eq!(vault.secret("token").unwrap_err(), Reason::Denied);
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        assert_eq!(vault.secret("token")?.as_str(), "value");
        assert_eq!(vault.secret("../token").unwrap_err(), Reason::Invalid);
        assert_eq!(vault.secret("absent").unwrap_err(), Reason::Denied);
    }
    Ok(())
}

#[test]
fn fake_provider_witness_authentication_and_replay() -> Test {
    let local = FakeProvider::local("w-local")?;
    assert_eq!(
        local.offer(Capability::Witness).status,
        Err(Reason::Unsupported)
    );
    let sample_ballot = BallotRequest {
        workspace: "ws-1".to_owned(),
        topology: vec!["a".to_owned(), "b".to_owned(), "w".to_owned()],
        candidate: "b".to_owned(),
        generation: 2,
        watermark: 5,
    }
    .into_signed(None)?;
    assert_eq!(local.vote(&sample_ballot).unwrap_err(), Reason::Unsupported);

    let dir = tempfile::tempdir()?;
    let db_path = dir.path().join("witness.db");
    let fake = FakeProvider::open("cloud-witness", &db_path)?.with_key(b"witness-hmac-key");
    assert!(fake.offer(Capability::Witness).status.is_ok());

    assert_eq!(fake.vote(&sample_ballot).unwrap_err(), Reason::Denied);

    let authed_ballot = BallotRequest {
        workspace: "ws-1".to_owned(),
        topology: vec!["a".to_owned(), "b".to_owned(), "cloud-witness".to_owned()],
        candidate: "b".to_owned(),
        generation: 2,
        watermark: 10,
    }
    .into_signed(Some(b"witness-hmac-key"))?;
    let outcome = fake
        .vote(&authed_ballot)?
        .decode(Some(b"witness-hmac-key"))?;
    assert!(outcome.granted);
    assert_eq!(outcome.promised, 2);

    let key = Some(b"witness-hmac-key".as_slice());
    assert_eq!(fake.vote(&authed_ballot)?.decode(key)?, outcome);
    assert_eq!(
        fake.vote(&authed_ballot)?.decode(Some(b"wrong")),
        Err(Reason::Denied)
    );
    let mut request = authed_ballot.decode(key)?;
    assert_eq!(
        fake.vote(&request.into_signed(Some(b"wrong"))?),
        Err(Reason::Denied)
    );
    request.generation = 3;
    request.candidate = "cloud-witness".into();
    assert!(!fake.vote(&request.into_signed(key)?)?.decode(key)?.granted);
    request.candidate = "b".into();
    request.watermark = 9;
    assert!(!fake.vote(&request.into_signed(key)?)?.decode(key)?.granted);
    request.watermark = 10;
    request.topology[0] = "other".into();
    assert!(!fake.vote(&request.into_signed(key)?)?.decode(key)?.granted);
    drop(fake);
    let reopened = FakeProvider::open("cloud-witness", &db_path)?.with_key(b"witness-hmac-key");
    let saved = reopened.state("ws-1")?.expect("persisted witness state");
    assert_eq!(saved.promised, 2);
    assert_eq!(saved.candidate.as_deref(), Some("b"));
    assert_eq!(saved.watermark, 10);

    let competing_same_gen = BallotRequest {
        workspace: "ws-1".to_owned(),
        topology: vec!["a".to_owned(), "b".to_owned(), "cloud-witness".to_owned()],
        candidate: "a".to_owned(),
        generation: 2,
        watermark: 10,
    }
    .into_signed(Some(b"witness-hmac-key"))?;
    let refused = reopened
        .vote(&competing_same_gen)?
        .decode(Some(b"witness-hmac-key"))?;
    assert!(!refused.granted);

    reopened.set_offline(true);
    assert_eq!(reopened.vote(&authed_ballot).unwrap_err(), Reason::Offline);
    reopened.set_offline(false);

    Ok(())
}

#[test]
fn managed_witness_vote_endpoint() -> Test {
    let book = WitnessBook::memory()?;
    let script: support::Script = Box::new(move |seen: &Seen| {
        if seen.method == "POST"
            && seen.path == "/v1/workspaces/ws-remote/witness/vote"
            && seen.header("authorization") == Some("Bearer s3cr3t")
        {
            let body = seen.json();
            let raw = STANDARD
                .decode(body["ballot"].as_str().unwrap_or_default())
                .unwrap();
            let vote = book
                .vote(
                    "cloud-witness",
                    Some(b"witness-hmac-key"),
                    &SignedBallot(raw),
                )
                .unwrap();
            reply(200, &json!({ "vote": STANDARD.encode(&vote.0) }))
        } else {
            (401, vec![])
        }
    });
    let (_server, base) = http(script);
    let vault = secrets(&[("session", "s3cr3t")])?;
    let managed =
        OrbistManaged::connect(Id::new(2)?, Box::new(Https::new(&base)?), vault, "session");
    let remote_ballot = BallotRequest {
        workspace: "ws-remote".to_owned(),
        topology: vec!["a".to_owned(), "b".to_owned(), "cloud-witness".to_owned()],
        candidate: "b".to_owned(),
        generation: 3,
        watermark: 7,
    }
    .into_signed(Some(b"witness-hmac-key"))?;
    let signed_vote = managed.vote(&remote_ballot)?;
    let decoded = signed_vote.decode(Some(b"witness-hmac-key"))?;
    assert!(decoded.granted);
    assert_eq!(decoded.witness, "cloud-witness");
    assert_eq!(decoded.generation, 3);

    let disconnected = OrbistManaged::new(Id::new(2)?);
    assert_eq!(
        disconnected.vote(&remote_ballot).unwrap_err(),
        Reason::Unavailable
    );
    Ok(())
}
