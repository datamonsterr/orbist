use crate::{
    ApprovedPrune, Binding, Capability, Context, Copy, Destination, Digest, Effective, Id, Offer,
    Plan, Platform, Provider, ProviderKind, Reason, Receipt, SealedChunk, SealedManifest, Secrets,
    Service, Summary, Transition, Transport, Usage, digest,
    http::Req,
    remote::{Auth, Remote},
};
use serde_json::{Value, json};
use std::sync::Arc;

const DATA: &str = "/data";
const PORT: &str = "8787/tcp";
const LABEL: &str = "orbist.instance";

pub struct DockerSpec {
    pub image: String,
    pub container: String,
    pub volume: String,
    pub host_port: u16,
    pub token: String,
}

pub struct DockerEngine {
    engine: Box<dyn Transport>,
    secrets: Arc<dyn Secrets>,
    spec: DockerSpec,
    instance: Id,
}

fn handle(text: &str) -> Id {
    let hash = digest(text.as_bytes());
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&hash[..8]);
    Id::new((u64::from_be_bytes(bytes) >> 1).max(1)).unwrap_or_default()
}

fn valid(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

impl DockerEngine {
    pub fn new(
        engine: Box<dyn Transport>,
        secrets: Arc<dyn Secrets>,
        spec: DockerSpec,
        instance: Id,
    ) -> Result<Self, Reason> {
        if !valid(&spec.container) || !valid(&spec.volume) || spec.image.is_empty() {
            return Err(Reason::Invalid);
        }
        Ok(Self {
            engine,
            secrets,
            spec,
            instance,
        })
    }
    fn label(&self) -> String {
        self.instance.get().to_string()
    }
    fn volume(&self) -> Result<Id, Reason> {
        let path = format!("/volumes/{}", self.spec.volume);
        let found = self.engine.send(&Req::new("GET", path))?;
        match found.status {
            200 => {
                let volume: Value = found.json()?;
                if volume["Labels"][LABEL] != self.label().as_str() {
                    return Err(Reason::Conflict);
                }
            }
            404 => {
                let create = Req::new("POST", "/volumes/create").json(&json!({
                    "Name": self.spec.volume,
                    "Driver": "local",
                    "Labels": {LABEL: self.label()},
                }))?;
                let made = self.engine.send(&create)?;
                if made.status != 201 {
                    return Err(Reason::Unavailable);
                }
            }
            _ => return Err(Reason::Unavailable),
        }
        Ok(handle(&format!(
            "volume:{}:{}",
            self.spec.volume,
            self.label()
        )))
    }
    fn inspect(&self) -> Result<Option<Value>, Reason> {
        let path = format!("/containers/{}/json", self.spec.container);
        let response = self.engine.send(&Req::new("GET", path))?;
        match response.status {
            200 => Ok(Some(response.json()?)),
            404 => Ok(None),
            _ => Err(Reason::Unavailable),
        }
    }
    fn pull(&self) -> Result<(), Reason> {
        let path = format!("/images/create?fromImage={}", self.spec.image);
        let response = self.engine.send(&Req::new("POST", path))?;
        if response.status == 200 {
            Ok(())
        } else {
            Err(Reason::Unavailable)
        }
    }
    fn create(&self) -> Result<String, Reason> {
        let token = self.secrets.secret(&self.spec.token)?;
        let port = self.spec.host_port.to_string();
        let body = json!({
            "Image": self.spec.image,
            "Env": [
                format!("ORBIST_DB={DATA}/orbist.sqlite"),
                format!("ORBIST_TOKEN={}", token.as_str()),
            ],
            "ExposedPorts": {PORT: {}},
            "HostConfig": {
                "Mounts": [{"Type": "volume", "Source": self.spec.volume, "Target": DATA}],
                "PortBindings": {PORT: [{"HostIp": "127.0.0.1", "HostPort": port}]},
                "RestartPolicy": {"Name": "unless-stopped"},
            },
            "Labels": {LABEL: self.label()},
        });
        let path = format!("/containers/create?name={}", self.spec.container);
        let mut response = self
            .engine
            .send(&Req::new("POST", path.clone()).json(&body)?)?;
        orbist_trace::skip!("Container creation includes the private service token");
        if response.status == 404 && self.spec.image.contains('/') {
            self.pull()?;
            response = self.engine.send(&Req::new("POST", path).json(&body)?)?;
        }
        if response.status != 201 {
            return Err(Reason::Unavailable);
        }
        let made: Value = response.json()?;
        made["Id"]
            .as_str()
            .map(str::to_owned)
            .ok_or(Reason::Corrupt)
    }
    fn container(&self) -> Result<Id, Reason> {
        let id = match self.inspect()? {
            Some(found) => {
                let mounted =
                    found["Mounts"].as_array().into_iter().flatten().any(|m| {
                        m["Name"] == self.spec.volume.as_str() && m["Destination"] == DATA
                    });
                if !mounted || found["Config"]["Labels"][LABEL] != self.label().as_str() {
                    return Err(Reason::Conflict);
                }
                if found["State"]["Running"] == true {
                    return Ok(handle(&format!("container:{}", self.spec.container)));
                }
                found["Id"].as_str().ok_or(Reason::Corrupt)?.to_owned()
            }
            None => self.create()?,
        };
        let start = Req::new("POST", format!("/containers/{id}/start"));
        let started = self.engine.send(&start)?;
        if !matches!(started.status, 204 | 304) {
            return Err(Reason::Unavailable);
        }
        Ok(handle(&format!("container:{}", self.spec.container)))
    }
    #[must_use]
    pub fn data_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.spec.host_port)
    }
    pub fn running(&self) -> Result<(), Reason> {
        let found = self.inspect()?.ok_or(Reason::Unavailable)?;
        if found["State"]["Running"] != true || found["State"]["Health"]["Status"] == "unhealthy" {
            return Err(Reason::Unavailable);
        }
        Ok(())
    }
}

impl Platform for DockerEngine {
    fn ensure(&mut self, destination: Destination, binding: Binding) -> Result<Id, Reason> {
        if destination.kind != ProviderKind::Docker {
            return Err(Reason::Unsupported);
        }
        match binding {
            Binding::Volume => self.volume(),
            Binding::Container => {
                self.volume()?;
                self.container()
            }
            _ => Err(Reason::Unsupported),
        }
    }
}

pub struct Docker {
    service: Service,
    link: Option<Remote>,
    engine: Option<DockerEngine>,
}

impl Docker {
    #[must_use]
    pub fn new(instance: Id) -> Self {
        Self {
            service: Service::new(Self::destination_of(instance)),
            link: None,
            engine: None,
        }
    }
    fn destination_of(instance: Id) -> Destination {
        Destination {
            kind: ProviderKind::Docker,
            instance,
        }
    }
    #[must_use]
    pub fn connect(
        instance: Id,
        engine: DockerEngine,
        service: Box<dyn Transport>,
        secrets: Arc<dyn Secrets>,
    ) -> Self {
        let destination = Self::destination_of(instance);
        let token = engine.spec.token.clone();
        Self {
            service: Service::new(destination),
            link: Some(Remote {
                transport: service,
                auth: Auth {
                    secrets,
                    name: token,
                    header: "authorization",
                    scheme: "Bearer",
                },
                destination,
            }),
            engine: Some(engine),
        }
    }
    pub fn into_store(self, workspace: Id) -> Result<crate::Store, Reason> {
        orbist_trace::skip!("Transfer authenticated connection without logging its credentials");
        crate::Store::hosted(self.link.ok_or(Reason::Unavailable)?, workspace)
    }
    fn link(&self) -> Result<&Remote, Reason> {
        self.link.as_ref().ok_or(Reason::Unavailable)
    }
}

impl Provider for Docker {
    fn destination(&self) -> Destination {
        self.service.destination()
    }
    fn provision(&mut self, plan: &Plan, platform: &mut dyn Platform) -> Result<(), Reason> {
        self.service.provision(plan, platform)
    }
    fn health(&self) -> Result<(), Reason> {
        self.service.health()?;
        if let Some(engine) = &self.engine {
            engine.running()?;
        }
        Ok(())
    }
    fn summary(&self) -> Summary {
        self.service.summary()
    }
    fn offer(&self, capability: Capability) -> Effective {
        self.service.offer(capability)
    }
    fn inspect(&self, ctx: &Context) -> Result<Vec<Offer>, Reason> {
        self.link()?.inspect(ctx)
    }
    fn head(&self, ctx: &Context) -> Result<Option<Copy>, Reason> {
        self.link()?.head(ctx)
    }
    fn put(&self, ctx: &Context, chunk: &SealedChunk) -> Result<Digest, Reason> {
        self.link()?.put(ctx, chunk)
    }
    fn get(&self, ctx: &Context, digest: Digest) -> Result<SealedChunk, Reason> {
        self.link()?.get(ctx, digest)
    }
    fn publish(&self, ctx: &Context, manifest: &SealedManifest) -> Result<Copy, Reason> {
        self.link()?.publish(ctx, manifest)
    }
    fn transition(&self, ctx: &Context, step: &Transition) -> Result<Receipt, Reason> {
        self.link()?.transition(ctx, step)
    }
    fn receipt(&self, ctx: &Context) -> Result<Option<Receipt>, Reason> {
        self.link()?.receipt(ctx)
    }
    fn prune(&self, ctx: &Context, plan: &ApprovedPrune) -> Result<Usage, Reason> {
        self.link()?.prune(ctx, plan)
    }
}
