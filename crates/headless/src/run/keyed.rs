use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::Path,
};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_net::{KeyedTransport, Roster};
use orbist_protocol::NodeKey;

use super::{NodeArgs, NodeKind, RunError, Task, remote};

pub(super) async fn bind(
    node: NodeArgs,
    port: u16,
    directory: &Path,
    task: &mut Task,
) -> Result<KeyedTransport<remote::Way>, RunError> {
    orbist_trace::skip!("The caller records node.bind_failed with the address and error kind");
    let name = node
        .name
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| io::Error::other("LAN and SSH require --name"))?;
    let ip = node.bind.unwrap_or(IpAddr::V4(Ipv4Addr::LOCALHOST));
    if ip.is_unspecified() {
        return Err(io::Error::other("--bind must name a reachable interface").into());
    }
    let ssh = node.ssh.chosen();
    if (node.kind == NodeKind::Ssh) != ssh.is_some() {
        return Err(io::Error::other("use --node ssh and --ssh together").into());
    }
    let key = remote::device_key(directory)?;
    let own = remote::keyed(&key.fingerprint()?, &name);
    let mut pins = BTreeMap::new();
    let mut keys = BTreeSet::from([own.node_key.0.as_str()]);
    for pin in &node.pins {
        let (peer, fingerprint) = pin
            .split_once('=')
            .ok_or_else(|| io::Error::other("expected --pin NAME=FINGERPRINT"))?;
        if peer.trim().is_empty() || peer == name || pins.insert(peer, fingerprint).is_some() {
            return Err(io::Error::other("each pin must name a distinct peer").into());
        }
    }
    match task {
        Task::Work { offer, .. } => {
            let home = &offer.home.identity;
            if offer.device_name != name
                || home.device_name == name
                || home.tailnet_id != own.tailnet_id
            {
                return Err(io::Error::other("offer does not match this keyed device").into());
            }
            if pins
                .insert(&home.device_name, &home.node_key.0)
                .is_some_and(|pin| pin != home.node_key.0)
            {
                return Err(io::Error::other("offer conflicts with the pinned home key").into());
            }
        }
        Task::Coordinate {
            offers,
            standbys,
            witness,
        } => {
            for offer in offers {
                offer.pin = Some(NodeKey(required(&pins, &offer.name)?.to_owned()));
            }
            for peer in standbys.iter().chain(witness.iter()) {
                required(&pins, &peer.name)?;
            }
        }
        Task::Follow { home, peers } => {
            required(&pins, &home.name)?;
            for peer in peers {
                required(&pins, &peer.name)?;
            }
        }
    }
    let roster = Roster::default();
    for (peer, fingerprint) in pins {
        if !URL_SAFE_NO_PAD
            .decode(fingerprint)
            .is_ok_and(|bytes| bytes.len() == 32)
            || !keys.insert(fingerprint)
        {
            return Err(
                io::Error::other(format!("invalid or repeated fingerprint for {peer}")).into(),
            );
        }
        roster.trust(fingerprint.to_owned(), remote::keyed(fingerprint, peer));
    }
    KeyedTransport::bind(
        remote::Way::new(ssh)?,
        own,
        key,
        roster,
        SocketAddr::new(ip, port),
    )
    .await
    .map_err(|error| super::listening(error, "--port"))
}

fn required<'a>(pins: &BTreeMap<&str, &'a str>, name: &str) -> io::Result<&'a str> {
    orbist_trace::skip!("The caller returns this error and headless.failed records it");
    pins.get(name)
        .copied()
        .ok_or_else(|| io::Error::other(format!(
            "missing --pin for {name}: on {name} run `orbist --headless remote-key --state DIR` with the --state {name} uses (default ~/.local/state/orbist/<role>), then add --pin {name}=FINGERPRINT here"
        )))
}
