use std::{fs, io::Read, time::Duration};

use orbist_domain::tasks::TaskId;
use orbist_engine::work::{
    self, ArtifactError,
    artifacts::{self, Artifact, Backend, Kind},
};
use orbist_protocol::{Role, Timestamp};
use orbist_sim::Sim;
use orbist_store::{Change, Record, Scope};
use serde_json::json;
use sha2::{Digest, Sha256};

#[tokio::test(start_paused = true)]
async fn proof_and_legacy_artifacts_coexist() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let storage = tempfile::tempdir()?;
    let store = root.join("home.redb");
    let mut sim = Sim::new("home", "team");
    sim.reopen_home(&store)?;
    sim.add("worker", Role::Worker, "team")?;
    sim.pair("worker").await?;
    let worker = sim.peer("worker")?.clone();
    let owner = sim.peer("home")?.clone();
    let task = TaskId("task".into());
    let proof = Artifact::Proof("clip");
    let file = Artifact::File("clip");
    let video = vec![42; 131_073];
    fs::write(root.join("video"), &video)?;
    fs::write(root.join("legacy"), b"legacy")?;
    let home = sim.coordinator();
    for dot in [".", ".."] {
        let invalid = TaskId(dot.into());
        for (task, artifact) in [(&task, Artifact::Proof(dot)), (&invalid, proof)] {
            assert!(matches!(
                artifacts::metadata(home, task, artifact),
                Err(ArtifactError::Escaped)
            ));
        }
        assert!(matches!(
            artifacts::expire_proofs(home, &invalid, Timestamp(0), 2),
            Err(ArtifactError::Escaped)
        ));
    }
    let legacy_digest = orbist_fleet::hex(&Sha256::digest(b"legacy"));
    let legacy = Record {
        scope: Scope::Engine,
        key: "artifact/task".into(),
        updated_at: 0,
        value: json!({"root": root, "name": "legacy", "digest": legacy_digest}),
    };
    home.commit_with(None, &[Change::Put(legacy)])?;
    artifacts::share(
        home,
        &task,
        proof,
        root,
        "video",
        Some(storage.path()),
        false,
    )?;
    artifacts::share(home, &task, file, root, "legacy", None, false)?;
    sim.sync("worker").await?;
    sim.reopen_home(&store)?;
    let home = sim.coordinator();
    let legacy = artifacts::metadata(home, &task, Artifact::Legacy)?;
    assert_eq!(legacy.kind, Kind::File);
    assert_eq!(legacy.digest, legacy_digest);
    assert_eq!(legacy.size, 0);
    assert!(!legacy.pinned);
    assert_eq!(legacy.expires_at, None);
    assert_eq!(work::release_artifact(home, &worker, &task)?, b"legacy");
    assert_eq!(
        artifacts::metadata(home, &task, file)?.digest,
        legacy.digest
    );
    let shared = artifacts::metadata(home, &task, proof)?;
    assert!(
        home.lookup(Scope::Engine, "artifact/task/proof/clip")?
            .is_some()
    );
    assert_eq!(shared.kind, Kind::Proof);
    assert_eq!(shared.size, video.len() as u64);
    assert_eq!(
        shared.backend,
        Backend::Local {
            peer: owner.node_key.clone()
        }
    );
    assert_eq!(shared.digest, orbist_fleet::hex(&Sha256::digest(&video)));
    for viewer in [&owner, &worker] {
        let mut content = Vec::new();
        artifacts::release(home, viewer, &task, proof)?.read_to_end(&mut content)?;
        assert_eq!(content, video);
    }
    let future = json!({"type": "Drive", "id": "remote"});
    assert_eq!(serde_json::from_value::<Backend>(future)?, Backend::Unknown);
    let blob = fs::read_dir(storage.path())?
        .next()
        .ok_or_else(|| anyhow::anyhow!("missing proof"))??;
    fs::write(blob.path(), b"changed")?;
    assert!(matches!(
        artifacts::release(home, &worker, &task, proof),
        Err(ArtifactError::Integrity)
    ));
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn proof_expires_unless_pinned() -> anyhow::Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    let storage = tempfile::tempdir()?;
    let store = root.join("home.redb");
    let mut sim = Sim::new("home", "team");
    sim.reopen_home(&store)?;
    let owner = sim.peer("home")?.clone();
    let task = TaskId("task".into());
    fs::write(root.join("cast"), b"session")?;
    let home = sim.coordinator();
    work::share_artifact(home, &task, root, "cast")?;
    let keep = Artifact::Proof("v1..2");
    let expire = Artifact::Proof("expire");
    for (artifact, pinned) in [(keep, true), (expire, false)] {
        artifacts::share(
            home,
            &task,
            artifact,
            root,
            "cast",
            Some(storage.path()),
            pinned,
        )?;
    }
    let start = tokio::time::Instant::now();
    let now = || {
        let elapsed = u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX);
        Timestamp(1234_u64.saturating_add(elapsed))
    };
    artifacts::expire_proofs(home, &task, now(), 2)?;
    sim.reopen_home(&store)?;
    let home = sim.coordinator();
    assert_eq!(
        artifacts::metadata(home, &task, expire)?.expires_at,
        Some(Timestamp(172_801_234))
    );
    tokio::time::advance(Duration::from_millis(172_799_999)).await;
    assert_eq!(artifacts::sweep_proofs(home, storage.path(), now())?, 0);
    assert_eq!(fs::read_dir(storage.path())?.count(), 2);
    tokio::time::advance(Duration::from_millis(1)).await;
    assert_eq!(artifacts::sweep_proofs(home, storage.path(), now())?, 1);
    sim.reopen_home(&store)?;
    let home = sim.coordinator();
    assert_eq!(artifacts::sweep_proofs(home, storage.path(), now())?, 0);
    assert_eq!(fs::read_dir(storage.path())?.count(), 1);
    assert!(matches!(
        artifacts::metadata(home, &task, expire),
        Err(ArtifactError::Missing)
    ));
    assert!(artifacts::metadata(home, &task, keep)?.pinned);
    let mut content = String::new();
    artifacts::release(home, &owner, &task, keep)?.read_to_string(&mut content)?;
    assert_eq!(content, "session");
    assert_eq!(work::release_artifact(home, &owner, &task)?, b"session");
    Ok(())
}
