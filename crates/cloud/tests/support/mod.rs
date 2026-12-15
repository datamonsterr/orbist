#![allow(
    dead_code,
    clippy::expect_used,
    clippy::unwrap_used,
    clippy::panic,
    clippy::map_unwrap_or
)]
use std::{
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl Seen {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(n, _)| n.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(&self.body).unwrap_or(serde_json::Value::Null)
    }
}

pub type Script = Box<dyn FnMut(&Seen) -> (u16, Vec<u8>) + Send>;

pub fn json(status: u16, value: &serde_json::Value) -> (u16, Vec<u8>) {
    (status, serde_json::to_vec(value).unwrap_or_default())
}

pub struct Server {
    pub seen: Arc<Mutex<Vec<Seen>>>,
    stop: Arc<AtomicBool>,
    wake: Box<dyn Fn() + Send>,
    worker: Option<JoinHandle<()>>,
}

impl Server {
    pub fn requests(&self) -> Vec<Seen> {
        self.seen.lock().map(|s| s.clone()).unwrap_or_default()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        (self.wake)();
        if let Some(worker) = self.worker.take() {
            drop(worker.join());
        }
    }
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

pub fn read_request(stream: &mut impl Read) -> Option<Seen> {
    let mut raw = Vec::new();
    let mut buffer = [0; 4096];
    let split = loop {
        if let Some(i) = find(&raw, b"\r\n\r\n") {
            break i;
        }
        let n = stream.read(&mut buffer).ok()?;
        if n == 0 {
            return None;
        }
        raw.extend_from_slice(&buffer[..n]);
    };
    let head = String::from_utf8_lossy(&raw[..split]).into_owned();
    let mut lines = head.split("\r\n");
    let mut first = lines.next()?.split(' ');
    let method = first.next()?.to_owned();
    let path = first.next()?.to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(n, v)| (n.trim().to_owned(), v.trim().to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    let mut body = raw[split + 4..].to_vec();
    while body.len() < length {
        let n = stream.read(&mut buffer).ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&buffer[..n]);
    }
    body.truncate(length);
    Some(Seen {
        method,
        path,
        headers,
        body,
    })
}

pub fn respond(stream: &mut impl Write, status: u16, body: &[u8]) {
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    drop(stream.write_all(head.as_bytes()));
    drop(stream.write_all(body));
}

fn serve<S: Read + Write + Send + 'static>(
    accept: impl Fn() -> Option<S> + Send + 'static,
    mut script: Script,
    seen: Arc<Mutex<Vec<Seen>>>,
    stop: Arc<AtomicBool>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            let Some(mut stream) = accept() else { break };
            if stop.load(Ordering::SeqCst) {
                break;
            }
            let Some(request) = read_request(&mut stream) else {
                continue;
            };
            let (status, body) = script(&request);
            if let Ok(mut log) = seen.lock() {
                log.push(request);
            }
            respond(&mut stream, status, &body);
        }
    })
}

pub fn http(script: Script) -> (Server, String) {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let worker = serve(
        move || listener.accept().ok().map(|(s, _)| s),
        script,
        seen.clone(),
        stop.clone(),
    );
    let server = Server {
        seen,
        stop,
        wake: Box::new(move || drop(std::net::TcpStream::connect(address))),
        worker: Some(worker),
    };
    (server, format!("http://{address}"))
}

#[cfg(unix)]
pub fn unix(path: &std::path::Path, script: Script) -> Server {
    let listener = std::os::unix::net::UnixListener::bind(path).expect("bind");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let worker = serve(
        move || listener.accept().ok().map(|(s, _)| s),
        script,
        seen.clone(),
        stop.clone(),
    );
    let target = path.to_owned();
    Server {
        seen,
        stop,
        wake: Box::new(move || drop(std::os::unix::net::UnixStream::connect(&target))),
        worker: Some(worker),
    }
}

pub fn https(script: Script) -> (Server, String, Vec<u8>) {
    let certified = rcgen::generate_simple_self_signed(vec!["127.0.0.1".to_owned()]).expect("cert");
    let pem = certified.cert.pem().into_bytes();
    let key = rustls::pki_types::PrivateKeyDer::try_from(certified.signing_key.serialize_der())
        .expect("key");
    let config = Arc::new(
        rustls::ServerConfig::builder_with_provider(Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .expect("versions")
        .with_no_client_auth()
        .with_single_cert(vec![certified.cert.der().clone()], key)
        .expect("config"),
    );
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = listener.local_addr().expect("address");
    let seen = Arc::new(Mutex::new(Vec::new()));
    let stop = Arc::new(AtomicBool::new(false));
    let worker = serve(
        move || {
            let (tcp, _) = listener.accept().ok()?;
            let connection = rustls::ServerConnection::new(config.clone()).ok()?;
            Some(rustls::StreamOwned::new(connection, tcp))
        },
        script,
        seen.clone(),
        stop.clone(),
    );
    let server = Server {
        seen,
        stop,
        wake: Box::new(move || drop(std::net::TcpStream::connect(address))),
        worker: Some(worker),
    };
    (server, format!("https://{address}"), pem)
}
