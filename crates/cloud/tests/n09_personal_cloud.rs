use orbist_cloud::*;
use std::collections::BTreeSet;

type Test = Result<(), Box<dyn std::error::Error>>;

#[derive(Default)]
struct Api {
    created: Vec<Binding>,
    fail: Option<Binding>,
}
impl Platform for Api {
    fn ensure(&mut self, _: Destination, binding: Binding) -> Result<Id, Reason> {
        if self.fail.take_if(|b| *b == binding).is_some() {
            return Err(Reason::Offline);
        }
        self.created.push(binding);
        Id::new(self.created.len() as u64)
    }
}

fn destination(kind: ProviderKind) -> Destination {
    Destination {
        kind,
        ..Destination::default()
    }
}

#[test]
fn resolve_routes() -> Test {
    for primary in ProviderKind::ALL.map(destination) {
        let mut routes = Routes {
            primary,
            ..Routes::default()
        };
        let alt = Destination {
            instance: Id::new(42)?,
            kind: ProviderKind::OrbistManaged,
        };
        let mut provider = Service::new(alt);
        let mut plan = Plan::free();
        plan.allowed.remove(&Capability::Witness);
        provider.provision(&plan, &mut Api::default())?;
        let providers: [&dyn Provider; 1] = [&provider];
        for capability in Capability::ALL {
            routes.overrides.insert(capability, alt);
            let effective = routes.resolve(capability, &providers);
            assert!(!effective.inherited);
            assert_eq!(effective.destination, alt);
            assert_eq!(effective.status.is_ok(), capability != Capability::Witness);
            assert!(!effective.limits.is_empty());
            assert_eq!(effective.scopes, [Binding::Session]);
            for other in Capability::ALL {
                if other != capability {
                    assert_eq!(routes.resolve(other, &providers).destination, primary);
                }
            }
            routes.overrides.remove(&capability);
            assert!(routes.resolve(capability, &providers).inherited);
        }
    }
    let local = Service::default();
    assert!(local.health().is_ok());
    assert!(!local.summary().remote_recovery);
    assert_eq!(local.summary().missing, vec![]);
    assert!(!local.summary().categories.contains(&Category::RawEdits));
    Ok(())
}

#[test]
fn scoped_provision() -> Test {
    for binding in [Binding::Worker, Binding::D1] {
        let mut service = Service::new(destination(ProviderKind::Cloudflare));
        let mut api = Api::default();
        let mut plan = Plan::free();
        plan.granted.remove(&binding);
        assert_eq!(
            service.provision(&plan, &mut api),
            Err(Reason::MissingScope(binding))
        );
        assert!(service.summary().missing.contains(&binding));
        assert!(service.offer(Capability::Sync).status.is_err());
        assert_eq!(api.created, vec![]);
        plan.granted.insert(binding);
        api.fail = Some(Binding::D1);
        assert_eq!(service.provision(&plan, &mut api), Err(Reason::Offline));
        service.provision(&plan, &mut api)?;
        service.provision(&plan, &mut api)?;
        assert_eq!(api.created, [Binding::Worker, Binding::D1]);
        assert_eq!(service.summary().missing, vec![]);
    }
    Ok(())
}

#[test]
fn optional_bindings() -> Test {
    for optional in [Binding::R2, Binding::SqliteObject] {
        let mut service = Service::new(destination(ProviderKind::Cloudflare));
        let mut api = Api::default();
        let mut plan = Plan::free();
        service.provision(&plan, &mut api)?;
        plan.selected.insert(optional);
        for reason in [Reason::Paid, Reason::Unavailable] {
            plan.unavailable.insert(optional, reason);
            assert_eq!(service.provision(&plan, &mut api), Err(reason));
            assert!(service.health().is_ok());
            assert!(!api.created.contains(&optional));
        }
        plan.unavailable.clear();
        service.provision(&plan, &mut api)?;
        assert_eq!(api.created, [Binding::Worker, Binding::D1, optional]);
    }
    Ok(())
}

#[test]
fn reopen_volume() -> Test {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("data.sqlite");
    let docker = destination(ProviderKind::Docker);
    let mut api = Api::default();
    let mut service = Service::new(docker);
    service.provision(&Plan::free(), &mut api)?;
    service.provision(&Plan::free(), &mut api)?;
    assert_eq!(api.created, [Binding::Volume, Binding::Container]);
    let volume = Id::new(7)?;
    let db = Store::create(&path, docker, volume)?;
    db.write(1, Id::new(1)?, b"sealed")?;
    drop(db);
    assert!(Store::open(&path, docker, Id::new(2)?).is_err());
    assert!(Store::open(&dir.path().join("missing"), docker, volume).is_err());
    assert!(Store::create(&path, docker, volume).is_err());
    assert_eq!(Store::open(&path, docker, volume)?.head()?.revision, 1);
    Ok(())
}

#[test]
fn account_boundaries() -> Test {
    let ledger = Ledger::memory()?;
    for resource in Resource::SLOTS {
        let limit = resource.limit();
        for n in 1..=limit {
            let id = Id::new(n)?;
            ledger.reserve(resource, id, Id::new(1)?)?;
            assert_eq!(ledger.usage(resource)?.used, n);
        }
        let id = Id::new(1)?;
        ledger.reserve(resource, id, Id::new(2)?)?;
        ledger.release(resource, id, Id::new(1)?)?;
        for n in limit + 1..=limit + 2 {
            assert_eq!(
                ledger.reserve(resource, Id::new(n)?, id),
                Err(Reason::Full(resource))
            );
        }
        let usage = ledger.usage(resource)?;
        assert_eq!(usage.used, limit);
        assert_eq!(usage.action, Action::List(resource));
        ledger.release(resource, id, Id::new(2)?)?;
        ledger.reserve(resource, Id::new(limit + 1)?, id)?;
    }
    Ok(())
}

#[test]
fn storage_boundary() -> Test {
    let ledger = Ledger::memory()?;
    let first = Id::new(1)?;
    let next = Id::new(2)?;
    ledger.publish(first, 99_999_970, 29)?;
    assert_eq!(
        ledger.publish(next, 1, 1),
        Err(Reason::Full(Resource::Storage))
    );
    assert_eq!(ledger.usage(Resource::Storage)?.used, 99_999_999);
    assert_eq!(ledger.stored(first)?, Some(99_999_999));
    ledger.prune(first)?;
    ledger.publish(next, 1, 1)?;
    ledger.publish(next, 1, 1)?;
    assert_eq!(ledger.usage(Resource::Storage)?.used, 2);
    Ok(())
}

#[test]
fn monthly_reset() -> Test {
    let ledger = Ledger::memory()?;
    let origin = Id::new(5)?;
    let jan = Month::new(2028, 1)?;
    for n in 1..=1000 {
        assert!(ledger.accept(origin, Id::new(n)?, jan)?);
    }
    assert!(!ledger.accept(origin, Id::new(1000)?, jan)?);
    let next = Id::new(1001)?;
    assert_eq!(
        ledger.accept(origin, next, jan),
        Err(Reason::Full(Resource::Webhooks))
    );
    let feb = Month::new(2028, 2)?;
    assert_eq!(ledger.usage(Resource::Webhooks)?.reset, Some(feb));
    assert!(ledger.accept(origin, next, feb)?);
    assert!(!ledger.accept(origin, next, feb)?);
    assert_eq!(ledger.usage(Resource::Webhooks)?.used, 1);
    Ok(())
}

#[derive(Default)]
struct Runtime {
    live: Vec<u8>,
    version: u64,
    fail: Option<Stage>,
    called: BTreeSet<Stage>,
}
impl UpgradeHost for Runtime {
    fn step(&mut self, stage: Stage) -> Result<(), Reason> {
        self.called.insert(stage);
        if stage == Stage::Install {
            self.version += 1;
            if self.fail.is_some() {
                self.live.clear();
            }
        }
        if self.fail == Some(stage) {
            return Err(Reason::Unavailable);
        }
        Ok(())
    }
    fn snapshot(&self) -> (u64, Vec<u8>) {
        (self.version, self.live.clone())
    }
    fn restore(&mut self, (version, data): (u64, Vec<u8>)) {
        self.version = version;
        self.live = data;
    }
}

#[test]
fn compatible_upgrade() -> Test {
    for kind in ProviderKind::SELF_HOSTED {
        let mut service = Service::new(destination(kind));
        service.provision(&Plan::free(), &mut Api::default())?;
        let mut host = Runtime {
            live: vec![4],
            version: 1,
            ..Runtime::default()
        };
        service.pinned = true;
        service.upgrade(&mut host, Compatibility::Compatible)?;
        assert!(host.called.is_empty());
        service.pinned = false;
        for stage in Stage::ALL {
            host.fail = Some(stage);
            assert!(
                service
                    .upgrade(&mut host, Compatibility::Compatible)
                    .is_err()
            );
            assert_eq!(host.version, 1);
            assert_eq!(host.live, [4]);
        }
        host.fail = None;
        service.upgrade(&mut host, Compatibility::Compatible)?;
        assert_eq!(host.version, 2);
        assert_eq!(host.live, [4]);
        assert!(host.called.contains(&Stage::Probe));
    }
    Ok(())
}

#[test]
fn breaking_upgrade() -> Test {
    for kind in ProviderKind::SELF_HOSTED {
        let mut service = Service::new(destination(kind));
        service.provision(&Plan::free(), &mut Api::default())?;
        let mut host = Runtime {
            fail: Some(Stage::VerifyBackup),
            ..Runtime::default()
        };
        assert_eq!(
            service.upgrade(&mut host, Compatibility::Breaking { confirmed: false }),
            Err(Reason::Denied)
        );
        assert!(host.called.is_empty());
        assert!(
            service
                .upgrade(&mut host, Compatibility::Breaking { confirmed: true })
                .is_err()
        );
        assert!(!host.called.contains(&Stage::Install));
    }
    Ok(())
}

#[test]
fn configured_providers() -> Test {
    let mut providers: Vec<Box<dyn Provider>> = vec![
        Box::new(Local::default()),
        Box::new(OrbistManaged::new(Id::new(2)?)),
        Box::new(Cloudflare::new(Id::new(3)?)),
        Box::new(Docker::new(Id::new(4)?)),
    ];
    for (service, kind) in providers.iter_mut().zip(ProviderKind::ALL) {
        let mut api = Api::default();
        service.provision(&Plan::free(), &mut api)?;
        assert_eq!(service.destination().kind, kind);
        assert_eq!(service.summary().destination, service.destination());
        assert_eq!(
            api.created.contains(&Binding::Session),
            kind == ProviderKind::OrbistManaged
        );
        service.health()?;
    }
    Ok(())
}

fn moved_pair(dir: &std::path::Path) -> Result<(Store, Store, MovePlan), Reason> {
    let workspace = Id::new(1)?;
    let source = Store::create(&dir.join("a"), destination(ProviderKind::Local), workspace)?;
    let target = Store::stage(&dir.join("b"), destination(ProviderKind::Docker), workspace)?;
    let plan = source.plan(&target, Id::new(9)?)?;
    Ok((source, target, plan))
}

#[test]
fn write_receipts_bind_workspace_operation_epoch_and_digest() -> Test {
    let dir = tempfile::tempdir()?;
    let (source, target, plan) = moved_pair(dir.path())?;
    let op = Id::new(5)?;
    source.write(1, op, b"first")?;
    let receipt = source.write_receipt(op)?.ok_or("missing receipt")?;
    assert_eq!(
        (receipt.workspace, receipt.operation, receipt.epoch),
        (Id::new(1)?, op, 1)
    );
    source.write(1, op, b"first")?;
    assert_eq!(source.write_receipt(op)?, Some(receipt));
    assert_eq!(source.write(1, op, b"other"), Err(Reason::Conflict));
    assert_eq!(source.write(2, op, b"first"), Err(Reason::Stale));
    assert_eq!(source.head()?.revision, 1);
    let mut phase = Phase::Preflight;
    while phase != Phase::Active {
        phase = source.advance(&target, &plan, &plan, &Access::default(), &mut Direct)?;
    }
    assert_eq!(target.write_receipt(op)?, Some(receipt));
    target.write(2, op, b"first")?;
    assert_eq!(target.write(2, op, b"forged"), Err(Reason::Conflict));
    assert_eq!(target.head()?.revision, 1);
    Ok(())
}

#[test]
fn fencing_and_activation_advance_the_source_epoch() -> Test {
    let dir = tempfile::tempdir()?;
    let (source, target, plan) = moved_pair(dir.path())?;
    assert_eq!((source.epoch()?, target.epoch()?), (1, 0));
    let mut phase = Phase::Preflight;
    while phase != Phase::Verified {
        phase = source.advance(&target, &plan, &plan, &Access::default(), &mut Direct)?;
        assert_eq!(source.epoch()?, 1);
    }
    assert_eq!(
        source.advance(&target, &plan, &plan, &Access::default(), &mut Direct)?,
        Phase::Fenced
    );
    assert_eq!(source.epoch()?, 2);
    assert_eq!(source.write(1, Id::new(3)?, b"old"), Err(Reason::Stale));
    assert_eq!(source.write(2, Id::new(3)?, b"new"), Err(Reason::Stale));
    assert_eq!(target.write(2, Id::new(3)?, b"early"), Err(Reason::Stale));
    assert_eq!(
        source.advance(&target, &plan, &plan, &Access::default(), &mut Direct)?,
        Phase::Active
    );
    assert_eq!((source.epoch()?, target.epoch()?), (2, 2));
    target.write(2, Id::new(3)?, b"accepted")?;
    let back = target.plan(&source, Id::new(10)?)?;
    let mut phase = Phase::Preflight;
    while phase != Phase::Active {
        phase = target.advance(&source, &back, &back, &Access::default(), &mut Direct)?;
    }
    assert_eq!((target.epoch()?, source.epoch()?), (3, 3));
    source.write(3, Id::new(4)?, b"fresh")?;
    Ok(())
}
