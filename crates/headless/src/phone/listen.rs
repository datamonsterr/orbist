use std::{future::Future, io, net::SocketAddr, path::Path, pin::Pin, sync::Arc, time::Duration};

use orbist_protocol::{LocalView, PhoneRefusal, PhoneReply, PhoneRequest, PhoneView};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{Semaphore, mpsc, oneshot, watch},
};
use tokio_rustls::{TlsAcceptor, server::TlsStream};

use super::{Door, Job, Posting, greet, push, serve, tls, view_of};
use crate::local::{read_within, write};

pub(crate) type Whois =
    Arc<dyn Fn(SocketAddr) -> Pin<Box<dyn Future<Output = Option<String>> + Send>> + Send + Sync>;

const QUEUE: usize = 16;
const CONNECTIONS: usize = 64;
const GREETING: Duration = Duration::from_secs(10);
const GREETING_BYTES: usize = 4 << 10;
const FRAME_BYTES: usize = 16 << 20;
const REFRESH: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct Shared {
    jobs: mpsc::Sender<Job>,
    views: watch::Receiver<LocalView>,
    whois: Whois,
}

pub(crate) struct Started {
    pub jobs: mpsc::Receiver<Job>,
    pub door: Door,
}

pub(crate) async fn start(
    directory: &Path,
    address: SocketAddr,
    views: watch::Receiver<LocalView>,
    whois: Whois,
    relay: Option<Posting>,
) -> io::Result<Started> {
    let identity = tls::Identity::load(directory)?;
    let acceptor = TlsAcceptor::from(Arc::new(identity.server()?));
    let listener = TcpListener::bind(address).await?;
    let door = Door {
        address: listener.local_addr()?,
        pin: identity.pin,
    };
    let (jobs, received) = mpsc::channel(QUEUE);
    let shared = Shared { jobs, views, whois };
    if let Some(relay) = relay {
        tokio::spawn(push::notify(
            shared.jobs.clone(),
            shared.views.clone(),
            relay,
        ));
    }
    tokio::spawn(accept(listener, acceptor, shared));
    Ok(Started {
        jobs: received,
        door,
    })
}

async fn accept(listener: TcpListener, acceptor: TlsAcceptor, shared: Shared) {
    let slots = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let accepted = tokio::select! {
            accepted = listener.accept() => accepted,
            () = shared.jobs.closed() => return,
        };
        let Ok((stream, peer)) = accepted else {
            tokio::time::sleep(REFRESH).await;
            continue;
        };
        let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else {
            continue;
        };
        let (acceptor, shared) = (acceptor.clone(), shared.clone());
        tokio::spawn(async move {
            if let Err(error) = session(stream, peer, acceptor, shared).await
                && error.kind() != io::ErrorKind::UnexpectedEof
            {
                eprintln!("phone: {error}");
            }
            drop(slot);
        });
    }
}

async fn within<T>(work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
    tokio::time::timeout(GREETING, work)
        .await
        .map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

pub(crate) async fn ask<T: Send + 'static>(
    jobs: &mpsc::Sender<Job>,
    job: impl FnOnce(&mut orbist_fleet::Coordinator, &mut crate::service::Service) -> T + Send + 'static,
) -> io::Result<T> {
    let (done, answered) = oneshot::channel();
    let job: Job = Box::new(move |home, service| {
        done.send(job(home, service)).ok();
    });
    let gone = || io::Error::from(io::ErrorKind::BrokenPipe);
    jobs.send(job).await.map_err(|_| gone())?;
    answered.await.map_err(|_| gone())
}

async fn session(
    stream: TcpStream,
    peer: SocketAddr,
    acceptor: TlsAcceptor,
    shared: Shared,
) -> io::Result<()> {
    let mut stream = within(acceptor.accept(stream)).await?;
    let certificate = stream
        .get_ref()
        .1
        .peer_certificates()
        .and_then(<[_]>::first)
        .ok_or_else(|| io::Error::other("no phone certificate"))?;
    let pin = tls::pin(certificate)?;
    let node = (shared.whois)(peer).await;
    let first: PhoneRequest = within(read_within(&mut stream, GREETING_BYTES)).await?;
    let seen = pin.clone();
    let welcomed = ask(&shared.jobs, move |home, _| {
        greet(home, &seen, node.as_deref(), &first)
    })
    .await?;
    write(&mut stream, &welcomed).await?;
    if !matches!(welcomed, PhoneReply::Welcome { .. }) {
        return Ok(());
    }
    loop {
        let request: PhoneRequest = read_within(&mut stream, FRAME_BYTES).await?;
        if let PhoneRequest::Watch { project } = &request {
            let project = project.clone();
            return watch(stream, shared, pin, project).await;
        }
        let held = pin.clone();
        let leaving = request == PhoneRequest::Leave;
        let reply = ask(&shared.jobs, move |home, service| {
            serve(home, service, &held, request)
        })
        .await?;
        let removed = matches!(
            reply,
            PhoneReply::Refused {
                code: PhoneRefusal::Unpaired,
                ..
            }
        );
        write(&mut stream, &reply).await?;
        if leaving || removed {
            return Ok(());
        }
    }
}

async fn watch(
    mut stream: TlsStream<TcpStream>,
    mut shared: Shared,
    pin: String,
    project: Option<String>,
) -> io::Result<()> {
    let mut sent: Option<PhoneView> = None;
    let mut refresh = tokio::time::interval(REFRESH);
    loop {
        tokio::select! {
            changed = shared.views.changed() => {
                if changed.is_err() {
                    return Ok(());
                }
            }
            _ = refresh.tick() => {}
        }
        let (held, wanted) = (pin.clone(), project.clone());
        let reply = ask(&shared.jobs, move |home, service| {
            serve(
                home,
                service,
                &held,
                PhoneRequest::Watch { project: wanted },
            )
        })
        .await?;
        let PhoneReply::View(view) = reply else {
            return write(&mut stream, &reply).await;
        };
        if sent.as_ref() != Some(&*view) {
            sent = Some((*view).clone());
            write(&mut stream, &PhoneReply::View(view)).await?;
        }
    }
}

pub(crate) async fn current(
    jobs: &mpsc::Sender<Job>,
) -> io::Result<(Vec<super::Phone>, PhoneView)> {
    ask(jobs, |home, _| {
        let phones = super::phones(home).map_err(io::Error::other)?;
        let view = view_of(home, None).map_err(io::Error::other)?;
        Ok((phones, view))
    })
    .await?
}
