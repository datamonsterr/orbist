use std::{
    collections::BTreeMap,
    fmt::Write as _,
    io::{BufRead, BufReader, Cursor, Write},
    net::TcpListener,
    thread,
};

use flate2::{Compression, write::GzEncoder};
use minisign::{KeyAlgorithm, KeyPair};
use sha2::{Digest, Sha256};

pub fn script(version: &str, exit: u8) -> String {
    format!("#!/bin/sh\necho orbist {version}\nexit {exit}\n")
}

fn archive(body: &str) -> Vec<u8> {
    let mut packed = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::fast()));
    let mut header = tar::Header::new_ustar();
    header.set_size(body.len() as u64);
    header.set_mode(0o755);
    header.set_cksum();
    packed
        .append_data(&mut header, "orbist", body.as_bytes())
        .unwrap();
    packed.into_inner().unwrap().finish().unwrap()
}

fn serve(files: BTreeMap<String, Vec<u8>>, listener: TcpListener) {
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut header = String::new();
            while reader.read_line(&mut header).unwrap() > 2 {
                header.clear();
            }
            let path = request.split_whitespace().nth(1).unwrap_or_default();
            let found = files.get(path);
            let status = if found.is_some() {
                "200 OK"
            } else {
                "404 Not Found"
            };
            let body = found.cloned().unwrap_or_default();
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&body).unwrap();
        }
    });
}

pub struct Published {
    pub url: String,
    pub key: String,
}

pub fn publish(new: &str, forge_metadata: bool, forge_artifact: bool) -> Published {
    let signer = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap();
    let stranger = KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap();
    let sign = |bytes: &[u8], forged: bool| {
        let pair = if forged { &stranger } else { &signer };
        minisign::sign(None, &pair.sk, Cursor::new(bytes), None, None)
            .unwrap()
            .into_string()
            .into_bytes()
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let packed = archive(new);
    let mut digest = String::new();
    for byte in Sha256::digest(&packed) {
        write!(digest, "{byte:02x}").unwrap();
    }
    let manifest = serde_json::json!({
        "schemaVersion": 1,
        "version": "0.2.0",
        "channel": "stable",
        "minSupportedVersion": "0.1.0",
        "releaseNotesUrl": "https://example.invalid/notes",
        "artifacts": (["desktop", "headless"].map(|kind| serde_json::json!({
            "kind": kind,
            "os": if cfg!(target_os = "macos") { "macos" } else { "linux" },
            "arch": if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" },
            "url": format!("{base}/orbist.tar.gz"),
            "sha256": digest,
        }))),
        "highlights": ["history"],
        "changes": [{"id":"history","title":"Update history","body":"Read earlier notes","docsPages":["docs/updates"]}],
    })
    .to_string()
    .into_bytes();
    let files = BTreeMap::from([
        (
            "/manifest.json.minisig".to_owned(),
            sign(&manifest, forge_metadata),
        ),
        ("/manifest.json".to_owned(), manifest),
        (
            "/orbist.tar.gz.minisig".to_owned(),
            sign(&packed, forge_artifact),
        ),
        ("/orbist.tar.gz".to_owned(), packed),
    ]);
    serve(files, listener);
    Published {
        url: format!("{base}/manifest.json"),
        key: signer.pk.to_base64(),
    }
}
