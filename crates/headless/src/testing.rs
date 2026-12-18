use std::{
    io,
    net::{Ipv4Addr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, mpsc::channel},
    thread::{self, JoinHandle},
};

use orbist_engine::execution::Programs;
use orbist_fleet::{Coordinator, Durable};
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_store::Store;
use tokio::sync::mpsc;

#[cfg(all(test, unix))]
use crate::phone::{Posting, Whois};
use crate::staged::Staged;
use crate::{local, phone, phone::Gate, run, service::Service};

struct Phones {
    eager: bool,
    gate: Gate,
}

impl Default for Phones {
    fn default() -> Self {
        orbist_trace::skip!("Test harness default configuration for loopback phone gate");
        Self {
            eager: false,
            gate: Gate {
                listen: Some(SocketAddr::from(([127, 0, 0, 1], 0))),
                tailnet: Ipv4Addr::LOCALHOST.into(),
                whois: Arc::new(|_| Box::pin(async { None })),
                relay: None,
                announce: false,
                network: crate::service::cloud::NetworkGate::default(),
            },
        }
    }
}

use phone::Job;

type Ready = std::sync::mpsc::Sender<io::Result<Option<SocketAddr>>>;

pub struct Embedded {
    jobs: Option<mpsc::UnboundedSender<Job>>,
    thread: Option<JoinHandle<()>>,
}

async fn serve_with<S: Durable + 'static>(
    directory: PathBuf,
    programs: Programs,
    mut jobs: mpsc::UnboundedReceiver<Job>,
    phones: Phones,
    ready: Ready,
    cloud: crate::CloudRuntime,
    store: S,
) -> io::Result<()> {
    orbist_trace::skip!("Test harness helper running an embedded service over custom storage");
    let identity = PeerIdentity {
        node_key: NodeKey("loopback-embedded".to_owned()),
        tailnet_id: TailnetId("local".to_owned()),
        device_name: "embedded".to_owned(),
    };
    let store = Staged::new(store);
    let batch = store.batch();
    let address = SocketAddr::from(([127, 0, 0, 1], 0));
    let mut home = Coordinator::restore(identity, address, store).map_err(io::Error::other)?;
    let actions = run::actions(&[], &directory).map_err(io::Error::other)?;
    let (mut service, mut reports) = Service::start(
        &mut home,
        directory.clone(),
        programs,
        actions,
        batch,
        cloud,
    )
    .map_err(io::Error::other)?;
    let (_callers, mut calls) = local::listen(&directory, service.views())?;
    let gate = phones.gate;
    let mut calling = None;
    if phones.eager || phone::wanted(&home) {
        calling = Some(gate.open(&directory, &mut service).await?);
    }
    let door = service.door().map(|door| door.address);
    ready.send(Ok(door)).ok();
    loop {
        tokio::select! {
            job = jobs.recv() => match job {
                Some(job) => job(&mut home, &mut service),
                None => return Ok(()),
            },
            Some(job) = phone::next(&mut calling) => job(&mut home, &mut service),
            Some((request, reply, caller, _)) = calls.recv() => {
                if calling.is_none() {
                    calling = gate.open_on_request(&directory, &mut service, &request).await;
                }
                service.handle_as(&mut home, request, reply, &caller);
                continue;
            }
            Some(report) = reports.recv() => service.take(&mut home, report),
        }
        service.advance(&mut home);
    }
}

fn not_started(reason: &str) -> io::Error {
    io::Error::other(format!("the embedded service did not start: {reason}"))
}

impl Embedded {
    pub fn start(directory: &Path, programs: Programs) -> io::Result<Self> {
        Self::start_with_cloud(directory, programs, crate::CloudRuntime::open(directory)?)
    }

    pub fn start_with_cloud(
        directory: &Path,
        programs: Programs,
        cloud: crate::CloudRuntime,
    ) -> io::Result<Self> {
        Self::launch(directory, programs, Phones::default(), cloud).map(|(service, _)| service)
    }

    pub fn start_durable<S: Durable + 'static>(
        directory: &Path,
        programs: Programs,
        store: S,
    ) -> io::Result<Self> {
        orbist_trace::skip!("Test harness helper launching Embedded with custom durable storage");
        let cloud = crate::CloudRuntime::open(directory)?;
        Self::launch_with(directory, programs, Phones::default(), cloud, store)
            .map(|(service, _)| service)
    }

    #[cfg(all(test, unix))]
    pub(crate) fn start_with_phone(
        directory: &Path,
        programs: Programs,
        whois: Whois,
        relay: Option<Posting>,
    ) -> io::Result<(Self, SocketAddr)> {
        let mut phones = Phones {
            eager: true,
            ..Phones::default()
        };
        phones.gate.whois = whois;
        phones.gate.relay = relay;
        phones.gate.announce = true;
        let (service, door) =
            Self::launch(directory, programs, phones, crate::CloudRuntime::default())?;
        let door = door.ok_or_else(|| io::Error::other("no phone listener"))?;
        Ok((service, door))
    }

    #[cfg(all(test, unix))]
    pub(crate) fn start_with_phone_durable<S: Durable + 'static>(
        directory: &Path,
        programs: Programs,
        whois: Whois,
        relay: Option<Posting>,
        store: S,
    ) -> io::Result<(Self, SocketAddr)> {
        orbist_trace::skip!("Starts test service with phone listener over custom durable storage");
        let mut phones = Phones {
            eager: true,
            ..Phones::default()
        };
        phones.gate.whois = whois;
        phones.gate.relay = relay;
        phones.gate.announce = false;
        let cloud = crate::CloudRuntime::open(directory)?;
        let (service, door) = Self::launch_with(directory, programs, phones, cloud, store)?;
        let door = door.ok_or_else(|| io::Error::other("no phone listener"))?;
        Ok((service, door))
    }

    fn launch(
        directory: &Path,
        programs: Programs,
        phones: Phones,
        cloud: crate::CloudRuntime,
    ) -> io::Result<(Self, Option<SocketAddr>)> {
        std::fs::create_dir_all(directory)?;
        orbist_trace::skip!("Opens the embedded service store for desktop tests");
        let store = Store::open(&directory.join("orbist.redb"))
            .map_err(|error| not_started(&error.to_string()))?;
        Self::launch_with(directory, programs, phones, cloud, store)
    }

    fn launch_with<S: Durable + 'static>(
        directory: &Path,
        programs: Programs,
        phones: Phones,
        cloud: crate::CloudRuntime,
        store: S,
    ) -> io::Result<(Self, Option<SocketAddr>)> {
        orbist_trace::skip!("Starts the test service thread with the supplied store");
        std::fs::create_dir_all(directory)?;
        let directory = directory.to_owned();
        let (jobs, received) = mpsc::unbounded_channel();
        let (ready, started) = channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let failed = ready.clone();
        let thread = thread::spawn(move || {
            if let Err(error) = runtime.block_on(serve_with(
                directory, programs, received, phones, ready, cloud, store,
            )) && let Err(unsent) = failed.send(Err(error))
                && let Err(error) = unsent.0
            {
                orbist_trace::err!("embedded service: {error}");
            }
        });
        let door = match started.recv() {
            Ok(Ok(door)) => door,
            Ok(Err(error)) => return Err(not_started(&error.to_string())),
            Err(_) => return Err(not_started("its thread panicked")),
        };
        let service = Self {
            jobs: Some(jobs),
            thread: Some(thread),
        };
        Ok((service, door))
    }

    #[cfg(target_os = "linux")]
    #[must_use]
    pub fn before_sleep(&self) -> bool {
        orbist_trace::skip!("The service records the suspend transition");
        self.run_with_service(|home, service| {
            let (ready, mut received) = tokio::sync::oneshot::channel();
            service.take(home, crate::service::Report::BeforeSleep(ready));
            received.try_recv().is_ok()
        }) == Some(true)
    }

    pub fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Coordinator) -> T + Send + 'static,
    ) -> Option<T> {
        self.run_with_service(move |home, _| job(home))
    }

    pub(crate) fn run_with_service<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Coordinator, &mut Service) -> T + Send + 'static,
    ) -> Option<T> {
        let (answer, answered) = channel();
        self.jobs
            .as_ref()?
            .send(Box::new(move |home, service| {
                answer.send(job(home, service)).ok();
            }))
            .ok()?;
        answered.recv().ok()
    }
}

impl Drop for Embedded {
    fn drop(&mut self) {
        self.jobs.take();
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

pub fn prompt_hook(
    home: &mut Coordinator,
    data: &Path,
    harness: &str,
    input: &[u8],
) -> Option<serde_json::Value> {
    orbist_trace::skip!("Test hook helper that invokes system1 deliveries");
    let event = crate::standalone::decode(harness, "UserPromptSubmit", input)?;
    let orbist_protocol::LocalReply::System1Hook(result) =
        crate::system1::Deliveries::default().hook_with(home, data, &event, true)
    else {
        return None;
    };
    crate::standalone::encode(&event, result)
}

pub fn discovery(
    home: &mut Coordinator,
    data: &std::path::Path,
    actions: &orbist_engine::execution::ToolServer,
    mut launch: orbist_system1::HookEvent,
    line: &str,
) -> Option<String> {
    orbist_trace::skip!("Test discovery helper that builds fixtures");
    let mut sessions = crate::proxy_service::Proxies::default();
    sessions.handle(home, actions, data, &launch)?;
    launch.event = "policy".into();
    match sessions.handle(home, actions, data, &launch)? {
        orbist_protocol::LocalReply::Done => Some(line.into()),
        orbist_protocol::LocalReply::Output(value) => {
            let policy = serde_json::from_value(value).ok()?;
            Some(
                crate::proxy::reduce(line, &serde_json::from_str(line).ok()?, &policy, "")
                    .unwrap_or_else(|| line.into()),
            )
        }
        _ => None,
    }
}

pub fn proxy(
    home: &mut Coordinator,
    actions: &orbist_engine::execution::ToolServer,
    data: &std::path::Path,
    mut launch: orbist_system1::HookEvent,
    events: &[(&str, &str, serde_json::Value)],
) -> Vec<Option<orbist_protocol::LocalReply>> {
    let mut sessions = crate::proxy_service::Proxies::default();
    let mut replies = Vec::new();
    if sessions.handle(home, actions, data, &launch).is_none() {
        return replies;
    }
    launch.event = "policy".into();
    sessions.handle(home, actions, data, &launch);
    for (event, operation, payload) in events {
        launch.event = (*event).into();
        launch.operation = (*operation).into();
        launch.payload.clone_from(payload);
        replies.push(sessions.handle(home, actions, data, &launch));
    }
    replies
}

pub fn requery(
    home: &mut Coordinator,
    data: &std::path::Path,
    handle: &orbist_system1::Handle,
    offset: u64,
    limit: u32,
) -> orbist_protocol::LocalReply {
    crate::system1::requery(home, data, handle, offset, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_service_that_cannot_start_says_why() {
        let folder = tempfile::tempdir().unwrap();
        std::fs::write(folder.path().join("orbist.redb"), b"invalid database").unwrap();
        let refused = Embedded::start(folder.path(), Programs::none())
            .err()
            .unwrap()
            .to_string();
        assert!(
            refused.starts_with("the embedded service did not start: ")
                && refused.contains("Not a redb database: magic number mismatch"),
            "{refused}"
        );
    }
}
