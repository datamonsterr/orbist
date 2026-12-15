use std::{
    io,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::mpsc::channel,
    thread::{self, JoinHandle},
};

use orbist_engine::execution::Programs;
use orbist_fleet::Coordinator;
use orbist_protocol::{NodeKey, PeerIdentity, TailnetId};
use orbist_store::Store;
use tokio::sync::mpsc;

#[cfg(test)]
use crate::phone::{Posting, Whois};
use crate::staged::Staged;
use crate::{local, phone, run, service::Service};

#[derive(Default)]
struct Phones {
    #[cfg(test)]
    door: Option<(Whois, Option<Posting>)>,
}

type Job = Box<dyn FnOnce(&mut Coordinator) + Send>;

pub struct Embedded {
    jobs: Option<mpsc::UnboundedSender<Job>>,
    thread: Option<JoinHandle<()>>,
}

async fn serve(
    directory: PathBuf,
    programs: Programs,
    mut jobs: mpsc::UnboundedReceiver<Job>,
    phones: Phones,
    ready: std::sync::mpsc::Sender<Option<SocketAddr>>,
) -> io::Result<()> {
    let identity = PeerIdentity {
        node_key: NodeKey("loopback-embedded".to_owned()),
        tailnet_id: TailnetId("local".to_owned()),
        device_name: "embedded".to_owned(),
    };
    let store = Store::open(&directory.join("orbist.redb")).map_err(io::Error::other)?;
    let store = Staged::new(store);
    let batch = store.batch();
    let address = SocketAddr::from(([127, 0, 0, 1], 0));
    let mut home = Coordinator::restore(identity, address, store).map_err(io::Error::other)?;
    let actions = run::actions(&[], &directory).map_err(io::Error::other)?;
    let (mut service, mut reports) =
        Service::start(&mut home, directory.clone(), programs, actions, batch)
            .map_err(io::Error::other)?;
    let mut calls = local::listen(&directory, service.views())?;
    #[cfg(test)]
    let (door, mut calling) = match phones.door {
        Some((whois, relay)) => {
            let any = SocketAddr::from(([127, 0, 0, 1], 0));
            let started = phone::start(&directory, any, service.views(), whois, relay).await?;
            let door = started.door.address;
            service.open_door(started.door);
            (Some(door), Some(started.jobs))
        }
        None => (None, None),
    };
    #[cfg(not(test))]
    let (door, mut calling) = {
        let Phones {} = phones;
        (None, None)
    };
    ready.send(door).ok();
    loop {
        tokio::select! {
            job = jobs.recv() => match job {
                Some(job) => job(&mut home),
                None => return Ok(()),
            },
            Some(job) = phone::next(&mut calling) => job(&mut home, &mut service),
            Some((request, reply)) = calls.recv() => {
                service.handle(&mut home, request, reply);
                continue;
            }
            Some(report) = reports.recv() => service.take(&mut home, report),
        }
        service.advance(&mut home);
    }
}

impl Embedded {
    pub fn start(directory: &Path, programs: Programs) -> io::Result<Self> {
        Self::launch(directory, programs, Phones::default()).map(|(service, _)| service)
    }

    #[cfg(all(test, unix))]
    pub(crate) fn start_with_phone(
        directory: &Path,
        programs: Programs,
        whois: Whois,
        relay: Option<Posting>,
    ) -> io::Result<(Self, SocketAddr)> {
        let phones = Phones {
            door: Some((whois, relay)),
        };
        let (service, door) = Self::launch(directory, programs, phones)?;
        let door = door.ok_or_else(|| io::Error::other("no phone listener"))?;
        Ok((service, door))
    }

    fn launch(
        directory: &Path,
        programs: Programs,
        phones: Phones,
    ) -> io::Result<(Self, Option<SocketAddr>)> {
        std::fs::create_dir_all(directory)?;
        let directory = directory.to_owned();
        let (jobs, received) = mpsc::unbounded_channel();
        let (ready, started) = channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let thread = thread::spawn(move || {
            if let Err(error) =
                runtime.block_on(serve(directory, programs, received, phones, ready))
            {
                eprintln!("embedded service: {error}");
            }
        });
        let door = started
            .recv()
            .map_err(|_| io::Error::other("the embedded service did not start"))?;
        let service = Self {
            jobs: Some(jobs),
            thread: Some(thread),
        };
        Ok((service, door))
    }

    pub fn run<T: Send + 'static>(
        &self,
        job: impl FnOnce(&mut Coordinator) -> T + Send + 'static,
    ) -> Option<T> {
        let (answer, answered) = channel();
        self.jobs
            .as_ref()?
            .send(Box::new(move |home| {
                answer.send(job(home)).ok();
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
