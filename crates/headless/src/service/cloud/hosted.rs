use super::{CloudView, NetworkGate, Runtime};
use orbist_cloud::{
    Binding, Cloudflare, CloudflareApi, CloudflareVault, Compatibility, Destination, DirSecrets,
    Docker, DockerEngine, DockerSpec, Https, Id, OrbistManaged, Plan, Platform, Provider,
    ProviderKind, Reason, Req, Resp, Secrets, Service, Stage, Store, Transport, UnixSocket,
    UpgradeHost,
};
use orbist_protocol::cloud::ProviderSetup;
use std::{
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::Arc,
};

struct Guarded {
    transport: Box<dyn Transport>,
    gate: NetworkGate,
    kind: ProviderKind,
    offline: PathBuf,
    upgrading: PathBuf,
}
impl Transport for Guarded {
    fn send(&self, request: &Req) -> Result<Resp, Reason> {
        orbist_trace::skip!("Provider requests contain vault credentials");
        if self.offline.try_exists().unwrap_or(true) {
            return Err(Reason::Offline);
        }
        if self.upgrading.try_exists().unwrap_or(true) {
            return Err(Reason::Locked);
        }
        self.gate
            .mode()
            .send(self.kind, || self.transport.send(request))
    }
}

struct Provisioned;
impl Platform for Provisioned {
    fn ensure(&mut self, d: Destination, b: Binding) -> Result<Id, Reason> {
        orbist_trace::skip!("Bind an existing Managed session or a previously deployed Worker");
        if !matches!(
            (d.kind, b),
            (ProviderKind::OrbistManaged, Binding::Session)
                | (
                    ProviderKind::Cloudflare,
                    Binding::Worker | Binding::D1 | Binding::SqliteObject | Binding::R2
                )
        ) {
            return Err(Reason::Denied);
        }
        Ok(d.instance)
    }
}

const HOSTED: [(&str, ProviderKind, &[&str]); 3] = [
    ("managed", ProviderKind::OrbistManaged, &["endpoint"]),
    (
        "cloudflare",
        ProviderKind::Cloudflare,
        &["account", "api-token", "scopes"],
    ),
    ("docker", ProviderKind::Docker, &["endpoint", "port"]),
];

fn setup(dir: &Path, kind: ProviderKind, extra: &[&str]) -> ProviderSetup {
    orbist_trace::skip!("Inspect private provider files without exposing their paths or values");
    let secrets = DirSecrets::new(dir.to_owned());
    let mut missing = Vec::new();
    let mut problem = None;
    for name in ["instance", "token", "store-key"]
        .into_iter()
        .chain(extra.iter().copied())
    {
        if std::fs::symlink_metadata(dir.join(name))
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            missing.push(name.to_owned());
        } else if let Err(reason) = secrets.secret(name) {
            problem = Some(reason);
        }
    }
    ProviderSetup {
        kind,
        missing,
        problem,
    }
}

fn connect(
    gate: &NetworkGate,
    base: &Path,
    name: &str,
    kind: ProviderKind,
    workspace: Id,
) -> Result<(Service, Store), Reason> {
    orbist_trace::skip!("Setup reads private provider files");
    let dir = base.join(name);
    let secrets: Arc<dyn Secrets> = Arc::new(DirSecrets::new(dir.clone()));
    let id = Id::new(
        secrets
            .secret("instance")?
            .parse()
            .map_err(|_| Reason::Invalid)?,
    )?;
    let _key = orbist_cloud::unhex(&secrets.secret("store-key")?)?;
    let _token = secrets.secret("token")?;
    let guard = |transport: Box<dyn Transport>| -> Box<dyn Transport> {
        Box::new(Guarded {
            transport,
            gate: gate.clone(),
            kind,
            offline: base.join("strict-offline"),
            upgrading: dir.join("upgrading"),
        })
    };
    let https =
        |url: &str| -> Result<Box<dyn Transport>, Reason> { Ok(guard(Box::new(Https::new(url)?))) };
    let mut service = Service::new(Destination { kind, instance: id });
    let mut plan = Plan::free();
    let store = match kind {
        ProviderKind::OrbistManaged => {
            let url = secrets.secret("endpoint")?;
            service.provision(&plan, &mut Provisioned)?;
            OrbistManaged::connect(id, https(&url)?, secrets, "token").into_store(workspace)?
        }
        ProviderKind::Cloudflare => {
            let mut api = CloudflareApi::new(
                https("https://api.cloudflare.com/client/v4")?,
                secrets.clone(),
                CloudflareVault {
                    account: "account".into(),
                    token: "api-token".into(),
                    sync_token: "token".into(),
                },
                id,
            );
            plan.granted =
                serde_json::from_str(&secrets.secret("scopes")?).map_err(|_| Reason::Invalid)?;
            if dir.join("sqlite-object").exists() {
                plan.selected.insert(Binding::SqliteObject);
            }
            if dir.join("r2").exists() {
                plan.selected.insert(Binding::R2);
            }
            let url = deployment(&dir, secrets.as_ref(), &mut service, &plan, &mut api)?;
            Cloudflare::connect(id, https(&url)?, secrets, "token").into_store(workspace)?
        }
        ProviderKind::Docker => {
            let socket = PathBuf::from(secrets.secret("endpoint")?.as_str());
            if !socket.is_absolute() {
                return Err(Reason::Invalid);
            }
            let mut engine = DockerEngine::new(
                guard(Box::new(UnixSocket(socket))),
                secrets.clone(),
                DockerSpec {
                    image: "orbist-store:1".into(),
                    container: format!("orbist-{}", id.get()),
                    volume: format!("orbist-data-{}", id.get()),
                    host_port: secrets
                        .secret("port")?
                        .parse()
                        .map_err(|_| Reason::Invalid)?,
                    token: "token".into(),
                },
                id,
            )?;
            service.provision(&plan, &mut engine)?;
            let data = https(&engine.data_url())?;
            Docker::connect(id, engine, data, secrets).into_store(workspace)?
        }
        ProviderKind::Local => return Err(Reason::Invalid),
    };
    Ok((service, store))
}

pub(super) struct Driver(pub PathBuf);
impl Driver {
    fn run(&self, stage: &str) -> Result<(), Reason> {
        orbist_trace::event!("cloud.upgrade.stage","stage":stage);
        if self
            .0
            .join("../strict-offline")
            .try_exists()
            .unwrap_or(true)
        {
            return Err(Reason::Offline);
        }
        let status = Command::new(
            self.0
                .join("upgrade")
                .canonicalize()
                .map_err(|_| Reason::Unavailable)?,
        )
        .current_dir(&self.0)
        .arg(stage)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| Reason::Unavailable)?;
        if !status.success() {
            return Err(Reason::Unavailable);
        }
        Ok(())
    }
    fn recover(&self) -> Result<(), Reason> {
        orbist_trace::event!("cloud.upgrade.restore");
        self.run("restore")?;
        self.run("probe")?;
        self.run("reopen")?;
        std::fs::remove_file(self.0.join("upgrading")).map_err(|_| Reason::Unavailable)
    }
}
impl UpgradeHost for Driver {
    fn step(&mut self, stage: Stage) -> Result<(), Reason> {
        orbist_trace::skip!("Driver records each stage without command output");
        let marker = self.0.join("upgrading");
        match stage {
            Stage::Quiesce => {
                std::fs::File::create_new(&marker)
                    .map_err(|_| Reason::Locked)?
                    .sync_all()
                    .map_err(|_| Reason::Unavailable)?;
                if let Err(e) = self.run("backup") {
                    let _recovery = self.recover();
                    return Err(e);
                }
            }
            Stage::VerifyBackup => self.run("verify")?,
            Stage::Install => self.run("install")?,
            Stage::Probe => self.run("probe")?,
            Stage::Reopen => {
                self.run("reopen")?;
                std::fs::remove_file(marker).map_err(|_| Reason::Unavailable)?;
            }
        }
        Ok(())
    }
    fn snapshot(&self) -> (u64, Vec<u8>) {
        orbist_trace::skip!("Driver retains binary and database snapshots outside process memory");
        (1, Vec::new())
    }
    fn restore(&mut self, _snapshot: (u64, Vec<u8>)) {
        orbist_trace::skip!("Recovery leaves marker in place on failure");
        let _recovery = self.recover();
    }
}

impl Runtime {
    fn connected(&self, kind: ProviderKind) -> bool {
        orbist_trace::skip!("Local lookup in the registered providers");
        self.providers
            .iter()
            .any(|(provider, _)| provider.destination().kind == kind)
    }

    pub(super) fn provider_setup(&self) -> Vec<ProviderSetup> {
        orbist_trace::skip!("Read file names and cached registration failures without networking");
        let Some(vault) = &self.vault else {
            return Vec::new();
        };
        HOSTED
            .into_iter()
            .filter(|(_, kind, _)| !self.connected(*kind))
            .map(|(name, kind, extra)| {
                let mut status = setup(&vault.path(name), kind, extra);
                if status.missing.is_empty() && status.problem.is_none() {
                    status.problem = self
                        .connect_errors
                        .iter()
                        .find(|(k, _)| *k == kind)
                        .map(|(_, reason)| *reason)
                        .or_else(|| self.network_gate.mode().send(kind, || Ok(())).err());
                }
                status
            })
            .collect()
    }

    pub(super) fn register(&mut self, base: &Path, workspace: Id) {
        orbist_trace::skip!("Only successful provider registrations emit an event");
        self.connect_errors.clear();
        for (name, kind, extra) in HOSTED {
            if self.network_gate.mode().send(kind, || Ok(())).is_err() || self.connected(kind) {
                continue;
            }
            let driver = Driver(base.join(name));
            if ProviderKind::SELF_HOSTED.contains(&kind)
                && driver.0.join("upgrading").exists()
                && let Err(reason) = driver.recover()
            {
                self.connect_errors.push((kind, reason));
                continue;
            }
            let status = setup(&driver.0, kind, extra);
            if !status.missing.is_empty() || status.problem.is_some() {
                continue;
            }
            match connect(&self.network_gate, base, name, kind, workspace) {
                Ok(pair) => {
                    orbist_trace::event!("cloud.provider.connected");
                    if ProviderKind::SELF_HOSTED.contains(&kind)
                        && driver.0.join("upgrade").is_file()
                    {
                        self.drivers.push((pair.0.destination(), driver.0));
                    }
                    self.providers.push(pair);
                }
                Err(reason) => self.connect_errors.push((kind, reason)),
            }
        }
    }
    pub(super) fn automatic(&mut self, view: &CloudView) {
        orbist_trace::skip!("Driver traces upgrade stages");
        if !view.network.allows_network() || view.pinned || self.upgrade.is_some() {
            return;
        }
        let d = view.routes.primary;
        let Some((_, dir)) = self.drivers.iter().find(|(dest, _)| *dest == d) else {
            return;
        };
        let mut driver = Driver(dir.clone());
        if let Ok(value) = std::fs::read_to_string(dir.join("breaking")) {
            if let Some(id) = value.trim().parse().ok().and_then(|n| Id::new(n).ok()) {
                self.upgrade = Some((d, id, Box::new(driver)));
            }
        } else if dir.join("compatible").is_file()
            && let Some((service, _)) = self.provider(d)
        {
            let _result = service.upgrade(&mut driver, Compatibility::Compatible);
            self.drivers.retain(|(dest, _)| *dest != d);
        }
    }
}

fn deployment(
    dir: &Path,
    secrets: &dyn Secrets,
    service: &mut Service,
    plan: &Plan,
    api: &mut CloudflareApi,
) -> Result<String, Reason> {
    orbist_trace::skip!("Deployment receipt keeps a pinned Worker intact across restarts");
    let id = service.destination().instance;
    let receipt = dir.join("deployment");
    let account = secrets.secret("account")?;
    let selection = orbist_cloud::digest(
        &serde_json::to_vec(&(id, account.as_str(), &plan.selected))
            .map_err(|_| Reason::Invalid)?,
    );
    if receipt.try_exists().map_err(|_| Reason::Denied)? {
        let (prior, url): ([u8; 32], String) =
            serde_json::from_slice(&std::fs::read(&receipt).map_err(|_| Reason::Denied)?)
                .map_err(|_| Reason::Corrupt)?;
        if prior != selection {
            return Err(Reason::Conflict);
        }
        service.provision(plan, &mut Provisioned)?;
        Ok(url)
    } else {
        service.provision(plan, api)?;
        let url = api.worker_url().ok_or(Reason::Unavailable)?.to_owned();
        super::vault::write_private(
            &receipt,
            &serde_json::to_vec(&(selection, &url)).map_err(|_| Reason::Invalid)?,
        )
        .map_err(|_| Reason::Unavailable)?;
        Ok(url)
    }
}

#[test]
fn hosted_transport_checks_live_policy_before_sending() {
    use orbist_cloud::NetworkMode;
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct Fake(Arc<AtomicUsize>);
    impl Transport for Fake {
        fn send(&self, _: &Req) -> Result<Resp, Reason> {
            orbist_trace::skip!("Count fake provider requests");
            self.0.fetch_add(1, Ordering::Relaxed);
            Ok(Resp {
                status: 200,
                body: Vec::new(),
            })
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let gate = NetworkGate::default();
    let mut guarded = Guarded {
        transport: Box::new(Fake(calls.clone())),
        gate: gate.clone(),
        kind: ProviderKind::OrbistManaged,
        offline: dir.path().join("strict-offline"),
        upgrading: dir.path().join("upgrading"),
    };
    let request = Req::new("PUT", "/store");
    gate.set(NetworkMode::Privacy);
    assert_eq!(guarded.send(&request), Err(Reason::Denied));
    gate.set(NetworkMode::Offline);
    assert_eq!(guarded.send(&request), Err(Reason::Offline));
    guarded.kind = ProviderKind::Cloudflare;
    assert_eq!(guarded.send(&request), Err(Reason::Offline));
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    gate.set(NetworkMode::Privacy);
    guarded.send(&request).unwrap();
    guarded.kind = ProviderKind::OrbistManaged;
    gate.set(NetworkMode::Online);
    guarded.send(&request).unwrap();
    assert_eq!(calls.load(Ordering::Relaxed), 2);
}

#[test]
fn setup_tracks_missing_files_and_registration_failures() {
    use super::vault::write_private;
    let root = tempfile::tempdir().unwrap();
    let mut runtime = Runtime::open(root.path()).unwrap();
    let base = root.path().join("personal-cloud");
    let entries = runtime.provider_setup();
    assert_eq!(entries.len(), 3);
    assert_eq!(
        entries[0].missing,
        ["instance", "token", "store-key", "endpoint"]
    );
    assert_eq!(
        entries[1].missing,
        [
            "instance",
            "token",
            "store-key",
            "account",
            "api-token",
            "scopes"
        ]
    );
    assert_eq!(
        entries[2].missing,
        ["instance", "token", "store-key", "endpoint", "port"]
    );
    assert!(entries.iter().all(|entry| entry.problem.is_none()));

    let dir = base.join("managed");
    std::fs::create_dir(&dir).unwrap();
    write_private(&dir.join("instance"), b"invalid").unwrap();
    write_private(&dir.join("token"), b"placeholder").unwrap();
    assert_eq!(
        runtime.provider_setup()[0].missing,
        ["store-key", "endpoint"]
    );
    write_private(&dir.join("store-key"), &[b'0'; 64]).unwrap();
    write_private(&dir.join("endpoint"), b"https://example.invalid").unwrap();
    runtime.register(&base, Id::default());
    let entries = runtime.provider_setup();
    assert_eq!(entries[0].missing, [] as [String; 0]);
    assert_eq!(entries[0].problem, Some(Reason::Invalid));

    write_private(&dir.join("instance"), b"7").unwrap();
    let gate = runtime.network_gate.clone();
    gate.set(orbist_cloud::NetworkMode::Offline);
    runtime.register(&base, Id::default());
    assert_eq!(runtime.provider_setup()[0].problem, Some(Reason::Offline));
    gate.set(orbist_cloud::NetworkMode::Online);
    runtime.register(&base, Id::default());
    assert!(
        runtime
            .provider_setup()
            .iter()
            .all(|entry| entry.kind != ProviderKind::OrbistManaged)
    );
}

#[cfg(unix)]
#[test]
fn insecure_provider_file_is_denied_instead_of_missing() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("token");
    std::fs::write(&path, b"placeholder").unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let entry = setup(dir.path(), ProviderKind::Docker, &["endpoint", "port"]);
    assert_eq!(entry.problem, Some(Reason::Denied));
    assert!(!entry.missing.iter().any(|name| name == "token"));
}
