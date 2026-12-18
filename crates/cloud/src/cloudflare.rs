use crate::{
    ApprovedPrune, Binding, Capability, Context, Copy, Destination, Digest, Effective, Id, Offer,
    Plan, Platform, Provider, ProviderKind, Reason, Receipt, SealedChunk, SealedManifest, Secrets,
    Service, Summary, Transition, Transport, Usage, digest, hex,
    http::{Req, Resp},
    remote::{Auth, Remote},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

pub const WORKER: &str = include_str!("worker.mjs");
const COMPATIBILITY: &str = "2025-06-01";
const NOT_ENABLED: i64 = 10042;

pub struct Cloudflare {
    service: Service,
    link: Option<Remote>,
}

impl Cloudflare {
    #[must_use]
    pub fn new(instance: Id) -> Self {
        Self {
            service: Service::new(Self::destination_of(instance)),
            link: None,
        }
    }
    fn destination_of(instance: Id) -> Destination {
        Destination {
            kind: ProviderKind::Cloudflare,
            instance,
        }
    }
    #[must_use]
    pub fn connect(
        instance: Id,
        worker: Box<dyn Transport>,
        secrets: Arc<dyn Secrets>,
        sync_token: &str,
    ) -> Self {
        let destination = Self::destination_of(instance);
        Self {
            service: Service::new(destination),
            link: Some(Remote {
                transport: worker,
                auth: Auth {
                    secrets,
                    name: sync_token.to_owned(),
                    header: "authorization",
                    scheme: "Bearer",
                },
                destination,
            }),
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

impl Provider for Cloudflare {
    fn destination(&self) -> Destination {
        self.service.destination()
    }
    fn provision(&mut self, plan: &Plan, platform: &mut dyn Platform) -> Result<(), Reason> {
        self.service.provision(plan, platform)
    }
    fn health(&self) -> Result<(), Reason> {
        self.service.health()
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

pub struct CloudflareVault {
    pub account: String,
    pub token: String,
    pub sync_token: String,
}

#[derive(Deserialize)]
struct Envelope {
    success: bool,
    #[serde(default)]
    errors: Vec<Failure>,
    #[serde(default)]
    result: Value,
}

#[derive(Deserialize)]
struct Failure {
    code: i64,
}

pub struct CloudflareApi {
    api: Box<dyn Transport>,
    secrets: Arc<dyn Secrets>,
    vault: CloudflareVault,
    name: String,
    database: Option<String>,
    bucket: Option<String>,
    url: Option<String>,
    object: bool,
}

fn named(prefix: &str, instance: Id) -> String {
    format!("{prefix}-{}", instance.get())
}

fn handle(text: &str) -> Id {
    let hash = digest(text.as_bytes());
    let mut bytes = [0; 8];
    bytes.copy_from_slice(&hash[..8]);
    Id::new((u64::from_be_bytes(bytes) >> 1).max(1)).unwrap_or_default()
}

fn multipart(boundary: &str, metadata: &Value, module: &str) -> Vec<u8> {
    format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"metadata\"\r\nContent-Type: application/json\r\n\r\n{metadata}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"worker.mjs\"; filename=\"worker.mjs\"\r\nContent-Type: application/javascript+module\r\n\r\n{module}\r\n--{boundary}--\r\n"
    )
    .into_bytes()
}

impl CloudflareApi {
    #[must_use]
    pub fn new(
        api: Box<dyn Transport>,
        secrets: Arc<dyn Secrets>,
        vault: CloudflareVault,
        instance: Id,
    ) -> Self {
        orbist_trace::skip!("Vault references stay private until provisioning");
        Self {
            api,
            secrets,
            vault,
            name: named("orbist-sync", instance),
            database: None,
            bucket: None,
            url: None,
            object: false,
        }
    }
    #[must_use]
    pub fn worker_url(&self) -> Option<&str> {
        self.url.as_deref()
    }
    fn account(&self) -> Result<String, Reason> {
        let id = self.secrets.secret(&self.vault.account)?;
        if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(Reason::Invalid);
        }
        Ok(id.to_string())
    }
    fn call(&self, request: Req) -> Result<Resp, Reason> {
        let token = self.secrets.secret(&self.vault.token)?;
        self.api
            .send(&request.header("authorization", format!("Bearer {}", token.as_str())))
    }
    fn envelope(&self, request: Req) -> Result<(u16, Envelope), Reason> {
        let response = self.call(request)?;
        let envelope: Envelope = serde_json::from_slice(&response.body).unwrap_or(Envelope {
            success: false,
            errors: vec![],
            result: Value::Null,
        });
        if envelope.errors.iter().any(|e| e.code == NOT_ENABLED) {
            return Err(Reason::Paid);
        }
        match response.status {
            401 | 403 => Err(Reason::Denied),
            429 => Err(Reason::FairUse),
            _ => Ok((response.status, envelope)),
        }
    }
    fn ensure_database(&mut self, account: &str) -> Result<String, Reason> {
        if let Some(id) = &self.database {
            return Ok(id.clone());
        }
        let list = Req::new(
            "GET",
            format!("/accounts/{account}/d1/database?name={}", self.name),
        );
        let (status, found) = self.envelope(list)?;
        if status != 200 || !found.success {
            return Err(Reason::Unavailable);
        }
        let existing = found
            .result
            .as_array()
            .into_iter()
            .flatten()
            .find(|d| d["name"] == self.name.as_str())
            .and_then(|d| d["uuid"].as_str());
        let id = if let Some(id) = existing {
            id.to_owned()
        } else {
            let create = Req::new("POST", format!("/accounts/{account}/d1/database"))
                .json(&json!({"name": self.name}))?;
            let (status, made) = self.envelope(create)?;
            if !(200..300).contains(&status) || !made.success {
                return Err(Reason::Unavailable);
            }
            made.result["uuid"]
                .as_str()
                .ok_or(Reason::Corrupt)?
                .to_owned()
        };
        self.database = Some(id.clone());
        Ok(id)
    }
    fn ensure_bucket(&mut self, account: &str) -> Result<String, Reason> {
        if let Some(name) = &self.bucket {
            return Ok(name.clone());
        }
        let get = Req::new(
            "GET",
            format!("/accounts/{account}/r2/buckets/{}", self.name),
        );
        let (status, found) = self.envelope(get)?;
        if status == 404 {
            let create = Req::new("POST", format!("/accounts/{account}/r2/buckets"))
                .json(&json!({"name": self.name}))?;
            let (status, made) = self.envelope(create)?;
            if !(200..300).contains(&status) || !made.success {
                return Err(Reason::Unavailable);
            }
        } else if status != 200 || !found.success {
            return Err(Reason::Unavailable);
        }
        self.bucket = Some(self.name.clone());
        Ok(self.name.clone())
    }
    fn upload(&mut self, account: &str) -> Result<(), Reason> {
        let database = self.ensure_database(account)?;
        let sync = self.secrets.secret(&self.vault.sync_token)?;
        let mut bindings = vec![
            json!({"type": "d1", "name": "DB", "id": database}),
            json!({"type": "secret_text", "name": "SYNC_TOKEN", "text": sync.as_str()}),
        ];
        if let Some(bucket) = &self.bucket {
            bindings.push(json!({"type": "r2_bucket", "name": "BLOBS", "bucket_name": bucket}));
        }
        orbist_trace::skip!("Multipart upload contains the sync credential");
        let mut migrate = false;
        if self.object {
            let (status, scripts) = self.envelope(Req::new(
                "GET",
                format!("/accounts/{account}/workers/scripts"),
            ))?;
            if status != 200 || !scripts.success {
                return Err(Reason::Unavailable);
            }
            let script = scripts
                .result
                .as_array()
                .ok_or(Reason::Corrupt)?
                .iter()
                .find(|s| s["id"] == self.name);
            match script.and_then(|s| s["migration_tag"].as_str()) {
                None => migrate = true,
                Some("orbist-sqlite-v1") => (),
                Some(_) => return Err(Reason::Incompatible),
            }
            bindings.push(json!({"name":"WORKSPACES","type":"durable_object_namespace","class_name":"Workspace"}));
        }
        let mut metadata = json!({
            "main_module": "worker.mjs",
            "compatibility_date": COMPATIBILITY,
            "bindings": bindings,
        });
        if migrate {
            metadata["migrations"] =
                json!({"new_tag":"orbist-sqlite-v1","new_sqlite_classes":["Workspace"]});
        }
        let boundary = format!("orbist{}", hex(&crate::random::<8>()));
        let request = Req::new(
            "PUT",
            format!("/accounts/{account}/workers/scripts/{}", self.name),
        )
        .header(
            "content-type",
            format!("multipart/form-data; boundary={boundary}"),
        )
        .body(multipart(&boundary, &metadata, WORKER));
        let (status, uploaded) = self.envelope(request)?;
        if status != 200 || !uploaded.success {
            return Err(Reason::Unavailable);
        }
        let enable = Req::new(
            "POST",
            format!(
                "/accounts/{account}/workers/scripts/{}/subdomain",
                self.name
            ),
        )
        .json(&json!({"enabled": true}))?;
        let (status, enabled) = self.envelope(enable)?;
        if status != 200 || !enabled.success {
            return Err(Reason::Unavailable);
        }
        let domain = Req::new("GET", format!("/accounts/{account}/workers/subdomain"));
        let (status, domain) = self.envelope(domain)?;
        let subdomain = domain.result["subdomain"].as_str().ok_or(Reason::Corrupt)?;
        if status != 200 || subdomain.is_empty() {
            return Err(Reason::Unavailable);
        }
        self.url = Some(format!("https://{}.{subdomain}.workers.dev", self.name));
        Ok(())
    }
}

impl Platform for CloudflareApi {
    fn ensure(&mut self, destination: Destination, binding: Binding) -> Result<Id, Reason> {
        orbist_trace::event!("cloudflare.ensure");
        if destination.kind != ProviderKind::Cloudflare {
            return Err(Reason::Unsupported);
        }
        let account = self.account()?;
        match binding {
            Binding::D1 => {
                let id = self.ensure_database(&account)?;
                Ok(handle(&id))
            }
            Binding::SqliteObject => {
                self.object = true;
                self.upload(&account)?;
                Ok(handle(&format!("{}-workspace", self.name)))
            }
            Binding::Worker => {
                self.upload(&account)?;
                Ok(handle(&self.name))
            }
            Binding::R2 => {
                let bucket = self.ensure_bucket(&account)?;
                self.upload(&account)?;
                Ok(handle(&bucket))
            }
            _ => Err(Reason::Unsupported),
        }
    }
}
