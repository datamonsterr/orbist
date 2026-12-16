use super::*;
use serde_json::json;
use std::collections::BTreeSet;
#[test]
fn symlink_targets_may_not_leave_or_pass_through_another_symlink() {
    let targets: [(&str, &[u8]); 22] = [
        ("ok", b"tracked.txt"),
        ("dir/ok", b"../tracked.txt"),
        ("dir/hop", b".."),
        ("dir/esc", b"hop/.."),
        ("up", b".."),
        ("abs", b"/etc/passwd"),
        ("win", b"C:\\Windows"),
        ("unc", b"\\\\server\\share"),
        ("gitdir", b"dir/../.GIT/config"),
        ("loop", b"loop"),
        ("bad", b"\xff"),
        ("d/up", b".."),
        ("x", b"D/UP/.."),
        ("ok2", b"d/up"),
        ("\u{212A}", b"."),
        ("kv", b"k/.."),
        ("uni", "caf\u{e9}/x".as_bytes()),
        ("d/a\\b", b".."),
        ("xb", b"d/a\\b/.."),
        ("e\\f/y", b"../.."),
        ("dots", b".../x"),
        ("spaces", b"x/.. /y"),
    ];
    let links = validate::LinkPaths::new(targets.iter().map(|(path, _)| *path));
    let escaping: BTreeSet<&str> = targets
        .iter()
        .filter(|(path, target)| validate::escapes(&links, path, target))
        .map(|(path, _)| *path)
        .collect();
    assert_eq!(
        escaping,
        BTreeSet::from([
            "dir/esc", "up", "abs", "win", "unc", "gitdir", "bad", "x", "kv", "uni", "xb",
            "e\\f/y", "dots", "spaces"
        ])
    );
}
#[test]
fn sensitive_path_policy_matches_the_file_denylist() {
    let policy = SensitivePathPolicy::default();
    for path in [
        ".env",
        "config/.env.local",
        ".ENV.",
        "app/.env:stream",
        "keys/id_rsa",
        "deploy/id_ed25519.pub",
        "certs/server.PEM",
        "a/b.p12",
        ".ssh/config",
        "infra/.aws/credentials",
        ".npmrc",
        ".config/gh/hosts.yml",
        "home/.codex/auth.json",
        "sub/.git/config",
    ] {
        assert!(policy.blocks(path), "not blocked: {path}");
    }
    for path in [
        "src/main.rs",
        ".env.example",
        ".env.template",
        "docs/environment.md",
        ".github/workflows/ci.yml",
        "keyboard.rs",
        ".config/app.toml",
    ] {
        assert!(!policy.blocks(path), "blocked: {path}");
    }
}

fn manifest_for(pack: &[u8]) -> HandoffManifest {
    HandoffManifest {
        version: MANIFEST_VERSION,
        handoff_id: "12345678-1234-1234-1234-123456789abc".into(),
        object_format: "sha1".into(),
        prerequisites: vec!["a".repeat(40)],
        tip: "b".repeat(40),
        staged: None,
        snapshot: "c".repeat(40),
        source_branch: Some("main".into()),
        pack_bytes: pack.len() as u64,
        pack_sha256: sha256_hex(pack),
        chunk_bytes: u32::try_from(HANDOFF_CHUNK_BYTES).unwrap_or(u32::MAX),
        chunk_sha256: pack.chunks(HANDOFF_CHUNK_BYTES).map(sha256_hex).collect(),
        transcript: TranscriptSlice::default(),
    }
}

fn chunk_of(manifest: &HandoffManifest, pack: &[u8], index: usize) -> HandoffChunk {
    let start = index * HANDOFF_CHUNK_BYTES;
    let bytes = pack[start..(start + HANDOFF_CHUNK_BYTES).min(pack.len())].to_vec();
    HandoffChunk {
        handoff_id: manifest.handoff_id.clone(),
        index: u32::try_from(index).unwrap_or(u32::MAX),
        sha256: sha256_hex(&bytes),
        bytes,
    }
}

#[test]
fn chunks_are_checked_and_resumed_after_a_restart() -> Result<(), HandoffError> {
    let pack = vec![42; HANDOFF_CHUNK_BYTES + 99];
    let manifest = manifest_for(&pack);
    let now = SystemTime::UNIX_EPOCH;
    let first = chunk_of(&manifest, &pack, 0);
    let good = chunk_of(&manifest, &pack, 1);
    let mut stage = HandoffStaging::open(manifest.clone(), now, now)?;
    stage.accept(first.clone(), now)?;
    let mut flipped = good.clone();
    flipped.bytes[10] ^= 1;
    let mut wrong_sum = good.clone();
    wrong_sum.sha256 = "0".repeat(64);
    let mut short = good.clone();
    short.bytes.pop();
    for bad in [flipped, wrong_sum, short] {
        assert!(matches!(
            stage.accept(bad, now),
            Err(HandoffError {
                refusal: HandoffRefusal::ChecksumMismatch,
                ..
            })
        ));
    }
    let mut stranger = good.clone();
    stranger.handoff_id.push('x');
    assert!(stage.accept(stranger, now).is_err());
    assert_eq!(stage.missing(), [1]);
    assert!(stage.finish(now).is_err());
    drop(stage);
    let later = now + Duration::from_secs(60);
    let mut stage = HandoffStaging::open(manifest, now, later)?;
    let mut rotten = first.clone();
    rotten.bytes[0] ^= 1;
    assert!(stage.accept(rotten, later).is_err());
    stage.accept(good.clone(), later)?;
    stage.accept(good, later)?;
    assert_eq!(stage.missing(), [0]);
    stage.accept(first, later)?;
    assert_eq!(stage.finish(later)?.bytes(), pack);
    assert!(
        stage
            .finish(now + HANDOFF_STAGING_TTL + Duration::from_secs(1))
            .is_err()
    );
    Ok(())
}

#[test]
fn manifest_bounds_and_whole_pack_checksum() -> Result<(), HandoffError> {
    let mut m = manifest_for(b"x");
    m.pack_bytes = MAX_HANDOFF_PACK_BYTES as u64 + 1;
    assert!(matches!(
        m.validate(),
        Err(HandoffError {
            refusal: HandoffRefusal::PackTooLarge,
            ..
        })
    ));
    m.pack_bytes = 1;
    m.prerequisites.push("a".repeat(40));
    assert!(m.validate().is_err());
    m.prerequisites.pop();
    m.transcript.lines.push("one\ntwo".into());
    assert!(m.validate().is_err());
    m.transcript.lines.clear();
    m.pack_sha256 = sha256_hex(b"y");
    let now = SystemTime::UNIX_EPOCH;
    let mut stage = HandoffStaging::open(m.clone(), now, now)?;
    stage.accept(chunk_of(&m, b"x", 0), now)?;
    assert!(matches!(
        stage.finish(now),
        Err(HandoffError {
            refusal: HandoffRefusal::ChecksumMismatch,
            ..
        })
    ));
    m.handoff_id = "../id".into();
    assert!(m.validate().is_err());
    Ok(())
}

#[test]
fn reopen_and_conflicting_arguments() -> Result<(), HandoffError> {
    let m = manifest_for(b"x");
    let frame = json!({"reqId":"one","prompt":"private"});
    let r = Receipt::load_or_reserve("key", &frame, &m, None)?;
    let saved = r.encode()?;
    assert!(!String::from_utf8_lossy(&saved).contains("private"));
    let retry = json!({"reqId":"two","prompt":"private"});
    let mut r = Receipt::load_or_reserve("key", &retry, &m, Some(&saved))?;
    assert_eq!(r.phase(), Phase::Planned);
    assert!(
        Receipt::load_or_reserve("key", &json!({"prompt":"different"}), &m, Some(&saved)).is_err()
    );
    assert!(Receipt::load_or_reserve("key", &frame, &m, Some(b"broken")).is_err());
    let mut other = m.clone();
    other.transcript.lines.push("changed".into());
    assert!(Receipt::load_or_reserve("key", &frame, &other, Some(&saved)).is_err());
    let now = SystemTime::UNIX_EPOCH;
    let mut stage = HandoffStaging::open(m.clone(), now, now)?;
    stage.accept(chunk_of(&m, b"x", 0), now)?;
    let pack = stage.finish(now)?;
    let marker = sha256_hex(b"marker");
    assert!(r.bind(&marker).is_err());
    assert!(
        Receipt::load_or_reserve("key", &frame, &other, None)?
            .prepare(&pack, &marker)
            .is_err()
    );
    r.prepare(&pack, &marker)?;
    let mut r = Receipt::load_or_reserve("key", &frame, &m, Some(&r.encode()?))?;
    assert!(r.bind(&sha256_hex(b"wrong")).is_err());
    assert!(r.bind(&marker)?);
    let mut r = Receipt::load_or_reserve("key", &frame, &m, Some(&r.encode()?))?;
    assert_eq!(r.phase(), Phase::Bound);
    assert!(!r.bind(&marker)?);
    assert!(r.prepare(&pack, &marker).is_err());
    Ok(())
}

#[test]
fn paths_are_repository_relative() {
    for path in [
        "",
        "/abs",
        "../file",
        "a/./b",
        "a//b",
        "C:/x",
        "a\\b",
        "a:stream",
        "a/NuL.txt",
        "com1",
        "dir/lpt²",
        "a\0b",
        ".git/hooks",
        "x/.env",
        "x/.. /file",
    ] {
        assert!(!safe_path(path), "{path}");
    }
    assert!(safe_path("src/main.rs"));
}
