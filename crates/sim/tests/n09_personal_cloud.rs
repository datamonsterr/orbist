#[path = "support/cloud.rs"]
mod cloud;
#[path = "support/identity.rs"]
mod identity;
use orbist_cloud::*;
use std::sync::{Arc, Barrier};

type Test = Result<(), Box<dyn std::error::Error>>;
fn id(n: u64) -> Id {
    Id::new(n).unwrap_or_default()
}

#[test]
fn race_last_slot() -> Test {
    for resource in Resource::SLOTS {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("account");
        let ledger = Ledger::open(&path)?;
        for n in 1..resource.limit() {
            ledger.reserve(resource, id(n), id(1))?;
        }
        let barrier = Arc::new(Barrier::new(2));
        let workers = [id(11), id(12)].map(|device| {
            let other = Ledger::open(&path);
            let start = barrier.clone();
            std::thread::spawn(move || {
                start.wait();
                (
                    device,
                    other.and_then(|l| l.reserve(resource, device, id(1))),
                )
            })
        });
        let mut winner = None;
        let mut loser = None;
        for worker in workers {
            let (device, result) = worker.join().map_err(|_| "worker")?;
            match result {
                Ok(()) => winner = Some(device),
                Err(Reason::Full(full)) if full == resource => loser = Some(device),
                other => return Err(format!("{other:?}").into()),
            }
        }
        let device = winner.ok_or("no winner")?;
        ledger.reserve(resource, device, id(1))?;
        ledger.release(resource, device, id(1))?;
        ledger.reserve(resource, loser.ok_or("no loser")?, id(1))?;
    }
    Ok(())
}

#[test]
fn fair_use() -> Test {
    let dir = tempfile::tempdir()?;
    let local = Local::open(dir.path(), id(1))?;
    let ctx = |operation| Context {
        workspace: id(1),
        operation: id(operation),
        authority: 1,
        expected: 0,
        grant: id(77),
        deadline: 1_000,
    };
    let mut plan = Plan::free();
    plan.relay_remaining = Some(0);
    let mut managed = Service::new(dest(ProviderKind::OrbistManaged, 1));
    assert!(managed.provision(&plan, &mut Fake).is_ok());
    assert_eq!(
        managed.offer(Capability::Relay).status,
        Err(Reason::FairUse)
    );
    assert!(managed.offer(Capability::Sync).status.is_ok());
    assert!(Service::default().health().is_ok());

    let before = SealedChunk::new(b"sealed before the limit".to_vec())?;
    local.put(&ctx(10), &before)?;
    assert_eq!(local.get(&ctx(1), before.digest())?, before);
    let after = SealedChunk::new(b"sealed while relay is exhausted".to_vec())?;
    assert_eq!(local.put(&ctx(11), &after)?, after.digest());
    assert_eq!(local.get(&ctx(1), after.digest())?, after);

    for kind in [ProviderKind::Cloudflare, ProviderKind::Docker] {
        let mut added = Service::new(dest(kind, 2));
        assert!(added.provision(&Plan::free(), &mut Fake).is_ok());
        assert!(added.offer(Capability::Relay).status.is_ok());
        assert!(added.offer(Capability::Sync).status.is_ok());
    }
    assert_eq!(
        managed.offer(Capability::Relay).status,
        Err(Reason::FairUse)
    );
    Ok(())
}

struct Fake;
impl Platform for Fake {
    fn ensure(&mut self, _: Destination, _: Binding) -> Result<Id, Reason> {
        Ok(id(1))
    }
}

#[test]
fn durable_inbox() -> Test {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("inbox");
    let ledger = Ledger::open(&path)?;
    let month = Month::new(2026, 12)?;
    let notice = Delivery::sign(id(4), id(5), b"sealed", [4; 32])?;
    assert_eq!(
        ledger.receive(&notice, &[1; 32], month),
        Err(Reason::Denied)
    );
    assert!(ledger.receive(&notice, &[4; 32], month)?);
    assert!(!ledger.receive(&notice, &[4; 32], month)?);
    drop(ledger);
    let ledger = Ledger::open(&path)?;
    assert_eq!(ledger.pending()?, vec![(id(4), id(5), b"sealed".to_vec())]);
    ledger.finish(id(4), id(5), b"accepted")?;
    drop(ledger);
    let ledger = Ledger::open(&path)?;
    assert!(!ledger.receive(&notice, &[4; 32], month)?);
    assert_eq!(ledger.pending()?, vec![]);
    assert_eq!(
        ledger.finish(id(4), id(5), b"changed"),
        Err(Reason::Conflict)
    );
    assert_eq!(ledger.usage(Resource::Webhooks)?.used, 1);
    Ok(())
}

fn dest(kind: ProviderKind, n: u64) -> Destination {
    Destination {
        kind,
        instance: id(n),
    }
}
struct Pair {
    dir: tempfile::TempDir,
    source: Store,
    target: Store,
    plan: MovePlan,
}
impl Pair {
    fn new(from: ProviderKind, to: ProviderKind) -> Result<Self, Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let source = Store::create(&dir.path().join("a"), dest(from, 1), id(1))?;
        let target = Store::stage(&dir.path().join("b"), dest(to, 2), id(1))?;
        source.write(1, id(1), b"sealed IDs grants tasks tombstones")?;
        let plan = source.plan(&target, id(7))?;
        Ok(Self {
            dir,
            source,
            target,
            plan,
        })
    }
    fn advance(&self, transfer: &mut impl Transfer) -> Result<Phase, Reason> {
        self.source.advance(
            &self.target,
            &self.plan,
            &self.plan,
            &Access::default(),
            transfer,
        )
    }
    fn through(&self, end: Phase) -> Test {
        for _ in 0..7 {
            if self.advance(&mut Direct)? == end {
                return Ok(());
            }
        }
        Err("phase not reached".into())
    }
}
fn pair() -> Result<Pair, Box<dyn std::error::Error>> {
    Pair::new(ProviderKind::Local, ProviderKind::Docker)
}

struct Concurrent<'a>(&'a Store);
impl Transfer for Concurrent<'_> {
    fn send(&mut self, _: &mut Vec<Chunk>) -> Result<(), Reason> {
        self.0.write(1, id(2), b"pending approval")
    }
}
struct LostReply;
impl Transfer for LostReply {
    fn send(&mut self, _: &mut Vec<Chunk>) -> Result<(), Reason> {
        Ok(())
    }
    fn activated(&mut self) -> Result<(), Reason> {
        Err(Reason::Offline)
    }
}
#[test]
fn migrate_live() -> Test {
    for from in ProviderKind::ALL {
        for to in ProviderKind::ALL {
            if from == to {
                continue;
            }
            let p = Pair::new(from, to)?;
            assert_eq!(p.advance(&mut Concurrent(&p.source))?, Phase::Copying);
            assert_eq!(p.target.head()?.revision, 1);
            let path = p.dir.path().join("a");
            drop(p.source);
            let p = Pair {
                source: Store::open(&path, p.plan.from, id(1))?,
                ..p
            };
            p.through(Phase::Paused)?;
            p.source.buffer(id(3), b"inbox cursor")?;
            let frozen = p.source.head()?;
            p.through(Phase::Verified)?;
            assert_eq!(p.target.head()?.manifest, frozen.manifest);
            assert!(p.target.write(2, id(4), b"early").is_err());
            p.through(Phase::Active)?;
            assert_eq!(p.target.head()?.revision, 3);
            assert_eq!(p.target.read(id(2))?, b"pending approval");
            assert_eq!(p.target.read(id(3))?, b"inbox cursor");
            assert!(p.source.write(1, id(4), b"late").is_err());
        }
    }
    Ok(())
}

#[test]
fn preflight_refusal() -> Test {
    let p = pair()?;
    let mut wrong = p.plan;
    wrong.to.instance = id(9);
    let mut access = Access::default();
    assert_eq!(
        p.source
            .advance(&p.target, &p.plan, &wrong, &access, &mut Direct),
        Err(Reason::Denied)
    );
    access.allowed = false;
    assert_eq!(
        p.source
            .advance(&p.target, &p.plan, &p.plan, &access, &mut Direct),
        Err(Reason::Denied)
    );
    access.allowed = true;
    access.capacity = 1;
    assert_eq!(
        p.source
            .advance(&p.target, &p.plan, &p.plan, &access, &mut Direct),
        Err(Reason::Full(Resource::Storage))
    );
    assert_eq!(p.target.head()?.revision, 0);
    p.source.write(1, id(2), b"still live")?;
    p.through(Phase::Active)?;
    Ok(())
}

enum Fault {
    Drop,
    Corrupt,
    Fence,
}
impl Transfer for Fault {
    fn send(&mut self, chunks: &mut Vec<Chunk>) -> Result<(), Reason> {
        match self {
            Self::Drop => {
                chunks.pop();
            }
            Self::Corrupt => chunks[0].sealed[0] ^= 1,
            Self::Fence => {}
        }
        Ok(())
    }
    fn fence(&mut self) -> Result<(), Reason> {
        Err(Reason::Offline)
    }
}

#[test]
fn bad_final_copy() -> Test {
    for mut fault in [Fault::Drop, Fault::Corrupt, Fault::Fence] {
        let p = pair()?;
        p.through(if matches!(fault, Fault::Fence) {
            Phase::Verified
        } else {
            Phase::Paused
        })?;
        assert!(p.advance(&mut fault).is_err());
        assert!(p.target.write(2, id(3), b"stale").is_err());
        assert!(p.source.write(1, id(3), b"paused").is_err());
        p.source.abort(&p.target, &p.plan)?;
        p.source.write(1, id(3), b"resumed")?;
        assert!(p.advance(&mut Direct).is_err());
    }
    Ok(())
}

#[test]
fn uncertain_cutover() -> Test {
    let p = pair()?;
    p.through(Phase::Fenced)?;
    assert!(p.source.abort(&p.target, &p.plan).is_err());
    assert!(p.source.write(1, id(3), b"old").is_err());
    assert!(p.target.write(2, id(3), b"early").is_err());
    assert_eq!(p.advance(&mut LostReply), Err(Reason::Offline));
    drop((p.source, p.target));
    let a = Store::open(&p.dir.path().join("a"), p.plan.from, id(1))?;
    let b = Store::open(&p.dir.path().join("b"), p.plan.to, id(1))?;
    assert_eq!(a.receipt(&p.plan)?, Some(Phase::Fenced));
    assert_eq!(b.receipt(&p.plan)?, Some(Phase::Active));
    b.write(2, id(3), b"accepted")?;
    assert_eq!(
        a.advance(&b, &p.plan, &p.plan, &Access::default(), &mut Direct)?,
        Phase::Active
    );
    assert!(a.write(1, id(4), b"old").is_err());
    let plan = b.plan(&a, id(8))?;
    let reverse = Pair {
        dir: p.dir,
        source: b,
        target: a,
        plan,
    };
    reverse.through(Phase::Active)?;
    assert_eq!(reverse.target.read(id(3))?, b"accepted");
    assert!(reverse.target.write(1, id(4), b"stale").is_err());
    reverse.target.write(3, id(4), b"fresh")?;
    Ok(())
}

#[test]
fn retain_source() -> Test {
    for reverse in [false, true] {
        let p = pair()?;
        p.through(Phase::Active)?;
        assert!(p.source.cleanup(&p.plan, false).is_err());
        assert_eq!(p.source.head()?.revision, 1);
        if reverse {
            let plan = p.target.plan(&p.source, id(8))?;
            let q = Pair {
                dir: p.dir,
                source: p.target,
                target: p.source,
                plan,
            };
            q.through(Phase::Active)?;
            assert!(q.target.cleanup(&p.plan, true).is_err());
            assert_eq!(q.target.head()?.revision, 1);
        } else {
            p.source.cleanup(&p.plan, true)?;
            assert_eq!(p.source.head()?.revision, 0);
        }
    }
    Ok(())
}

use orbist_engine::{
    execution::Scrubber,
    personal_cloud::{NetworkMode, Sync},
};
use orbist_protocol::Role;
use orbist_sim::Sim;

async fn independent(kind: ProviderKind) -> Test {
    let dir = tempfile::tempdir()?;
    let mut fleet = Sim::new("home", "work");
    let mut profile = Profile::default();
    assert!(
        profile
            .sign_in(SignIn::Skip, &identity::Identity, "orbist", 0)?
            .is_none()
    );
    assert!(!profile.prompt(false));
    let dest = dest(kind, 1);
    let mut service = Service::new(dest);
    let mut log = cloud::PlatformLog::default();
    let mut plan = Plan::free();
    if kind != ProviderKind::Local {
        plan.allowed.remove(&Capability::Relay);
    }
    service.provision(&plan, &mut log)?;
    assert_eq!(service.destination(), dest);
    assert!(log.0.iter().all(|(d, _)| *d == dest));
    let routes = Routes {
        primary: dest,
        ..Routes::default()
    };
    assert!(
        routes
            .resolve(Capability::Relay, &[&service])
            .status
            .is_err()
    );
    if kind == ProviderKind::Local {
        assert_eq!(log.0, vec![]);
        assert_eq!(
            routes.resolve(Capability::Witness, &[&service]).status,
            Err(Reason::Unsupported)
        );
    }
    let worker = PrivateKey::generate();
    let mut keys = Custody::new(id(1), PrivateKey::generate().public());
    fleet.add("peer", Role::Worker, "work")?;
    fleet.pair("peer").await?;
    keys.authorize(worker.public())?;
    let mut sync = Sync::new(dest, id(1));
    sync.policy.network = NetworkMode::Privacy;
    sync.stage(
        &keys,
        id(2),
        &[(
            Category::Projects,
            serde_json::json!({"name":"private project"}),
        )],
        &Scrubber::new([])?,
    )?;
    let mut direct = Vec::new();
    sync.send_peer(
        &keys,
        worker.public(),
        worker.public(),
        true,
        None,
        |route, bytes| {
            assert_eq!(route, None);
            direct.extend_from_slice(bytes);
            Ok(())
        },
    )?;
    let mut peer = HighWater::open(&dir.path().join("peer"))?;
    let data = peer.accept(keys.pin(), &worker, &direct)?;
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&data)?[0][1]["name"],
        "private project"
    );
    let store = Store::create(&dir.path().join("primary"), dest, id(1))?;
    sync.retry(&keys, &service, &store, 1)?;
    assert_eq!(store.read(id(2))?, direct);
    if kind != ProviderKind::Local {
        routes.resolve(Capability::Inbox, &[&service]).status?;
        let inbox = Ledger::open(&dir.path().join("inbox"))?;
        let notice = Delivery::sign(id(1), id(2), &direct, [4; 32])?;
        let month = Month::new(2026, 12)?;
        assert_eq!(inbox.receive(&notice, &[3; 32], month), Err(Reason::Denied));
        assert!(inbox.receive(&notice, &[4; 32], month)?);
        assert!(!inbox.receive(&notice, &[4; 32], month)?);
        assert_eq!(inbox.pending()?, [(id(1), id(2), direct)]);
    }
    Ok(())
}

#[tokio::test(start_paused = true)]
async fn local_first() -> Test {
    independent(ProviderKind::Local).await
}

#[tokio::test(start_paused = true)]
async fn independent_hosts() -> Test {
    for kind in ProviderKind::SELF_HOSTED {
        independent(kind).await?;
    }
    Ok(())
}
