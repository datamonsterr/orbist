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

use crate::staged::Staged;
use crate::{local, run, service::Service};

type Job = Box<dyn FnOnce(&mut Coordinator) + Send>;

pub struct Embedded {
    jobs: Option<mpsc::UnboundedSender<Job>>,
    thread: Option<JoinHandle<()>>,
}

async fn serve(
    directory: PathBuf,
    programs: Programs,
    mut jobs: mpsc::UnboundedReceiver<Job>,
    ready: std::sync::mpsc::Sender<()>,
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
    ready.send(()).ok();
    loop {
        tokio::select! {
            job = jobs.recv() => match job {
                Some(job) => job(&mut home),
                None => return Ok(()),
            },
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
        std::fs::create_dir_all(directory)?;
        let directory = directory.to_owned();
        let (jobs, received) = mpsc::unbounded_channel();
        let (ready, started) = channel();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let thread = thread::spawn(move || {
            if let Err(error) = runtime.block_on(serve(directory, programs, received, ready)) {
                eprintln!("embedded service: {error}");
            }
        });
        started
            .recv()
            .map_err(|_| io::Error::other("the embedded service did not start"))?;
        Ok(Self {
            jobs: Some(jobs),
            thread: Some(thread),
        })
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
