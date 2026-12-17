use std::{
    io,
    net::{IpAddr, SocketAddr},
    path::Path,
    time::Duration,
};

use aws_lc_rs::hmac;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use orbist_fleet::Coordinator;
use orbist_net::{Connection, Direct, FramedConnection, KeyedTransport, Roster, Stream, Transport};
use orbist_protocol::{PairingOffer, Role, Timestamp};
use qrcodegen::{QrCode, QrCodeEcc};
use tokio::time::{Instant, timeout, timeout_at};

use super::{NodeArgs, NodeKind, OFFER_LIFETIME, RunError, now, remote, state};

const EXCHANGE: Duration = Duration::from_secs(10);
type Channel = FramedConnection<Stream>;

pub(super) struct Listener {
    tls: KeyedTransport<Direct>,
    roster: Roster,
}

pub(super) async fn listen(
    directory: &Path,
    address: SocketAddr,
    roster: Option<Roster>,
) -> Result<Option<Listener>, RunError> {
    orbist_trace::skip!("Only a LAN leader advertises codes in next");
    let Some(roster) = roster else {
        return Ok(None);
    };
    let key = remote::device_key(directory)?;
    let home = remote::keyed(&key.fingerprint()?, "home");
    let tls = KeyedTransport::bind(
        Direct,
        home,
        key,
        Roster::default(),
        SocketAddr::new(address.ip(), 0),
    )
    .await?;
    Ok(Some(Listener { tls, roster }))
}

fn advertise(address: SocketAddr, secret: [u8; 16]) -> io::Result<()> {
    orbist_trace::skip!("The terminal invitation must stay out of diagnostic logs");
    let mut payload = secret.to_vec();
    payload.extend(address.port().to_be_bytes());
    match address.ip() {
        IpAddr::V4(ip) => payload.extend(ip.octets()),
        IpAddr::V6(ip) => payload.extend(ip.octets()),
    }
    let command = format!("orbist worker --join L.{}", URL_SAFE_NO_PAD.encode(payload));
    let qr = QrCode::encode_text(&command, QrCodeEcc::Medium).map_err(io::Error::other)?;
    let mut output = String::new();
    let range = -4..qr.size() + 4;
    for y in range.clone().step_by(2) {
        for x in range.clone() {
            output.push(match (qr.get_module(x, y), qr.get_module(x, y + 1)) {
                (true, true) => ' ',
                (false, true) => '▀',
                (true, false) => '▄',
                (false, false) => '█',
            });
        }
        output.push('\n');
    }
    println!("{output}{command}");
    Ok(())
}

// Bind both TLS certificate proofs and distinguish the two directions to prevent reflection.
fn proof(key: &hmac::Key, side: &str, home: &str, worker: &str) -> hmac::Tag {
    orbist_trace::skip!("Authentication tags are never traced");
    hmac::sign(key, format!("{side}:{home}:{worker}").as_bytes())
}

fn verify(key: &hmac::Key, side: &str, home: &str, worker: &str, tag: &[u8]) -> io::Result<()> {
    orbist_trace::skip!("Authentication failures reveal neither fingerprints nor code");
    hmac::verify(key, format!("{side}:{home}:{worker}").as_bytes(), tag).map_err(|_| {
        io::Error::other("fingerprint mismatch or invalid, expired or used pairing code")
    })
}

fn authorize(
    key: &hmac::Key,
    home: &str,
    worker: &str,
    tag: &[u8],
    expires: Instant,
    at: Instant,
) -> bool {
    orbist_trace::skip!("Check freshness and the worker proof without recording the code");
    at < expires && verify(key, "worker", home, worker, tag).is_ok()
}

pub(super) struct Request {
    channel: Channel,
    roster: Roster,
}

pub(super) async fn next(listener: Option<&Listener>) -> Result<Request, RunError> {
    orbist_trace::skip!("The coordinator records the resulting pinned offer");
    let Some(listener) = listener else {
        return std::future::pending().await;
    };
    let home = &listener.tls.local_identity().node_key.0;
    loop {
        let mut secret = [0; 16];
        getrandom::fill(&mut secret).map_err(io::Error::other)?;
        let key = hmac::Key::new(hmac::HMAC_SHA256, &secret);
        let expires = Instant::now() + OFFER_LIFETIME;
        advertise(listener.tls.local_address(), secret)?;
        while let Ok(accepted) = timeout_at(expires, listener.tls.accept_unverified()).await {
            let Ok(mut channel) = accepted else { continue };
            let worker = channel.peer().node_key.0.clone();
            let exchange = async {
                channel
                    .send(proof(&key, "home", home, &worker).as_ref().to_vec())
                    .await?;
                let tag = channel.receive().await?;
                Ok::<_, RunError>(tag)
            };
            if let Ok(Ok(tag)) = timeout(EXCHANGE, exchange).await
                && authorize(&key, home, &worker, &tag, expires, Instant::now())
            {
                // Returning drops this code before the next connection can claim it.
                return Ok(Request {
                    channel,
                    roster: listener.roster.clone(),
                });
            }
        }
    }
}

impl Request {
    pub(super) fn issue(mut self, coordinator: &mut Coordinator) -> Result<(), RunError> {
        let pin = self.channel.peer().node_key.clone();
        if coordinator.member_name(&pin).is_some() || pin == coordinator.identity().node_key {
            return Ok(());
        }
        let name = format!("worker-{}", &pin.0[..10]);
        let expires = Timestamp(now().0.saturating_add(OFFER_LIFETIME.as_secs() * 1000));
        let offer = coordinator.issue_offer_to(&name, Role::Worker, expires, Some(pin.clone()))?;
        self.roster
            .trust(pin.0.clone(), remote::keyed(&pin.0, &name));
        orbist_trace::event!("pairing.offer_issued", "device": name.as_str());
        let bytes = serde_json::to_vec(&offer).map_err(io::Error::other)?;
        tokio::spawn(async move {
            if !matches!(
                timeout(EXCHANGE, self.channel.send(bytes)).await,
                Ok(Ok(()))
            ) {
                eprintln!("LAN pairing interrupted; use the latest code");
            }
        });
        Ok(())
    }
}

pub(super) async fn resolve(node: &mut NodeArgs, input: &str) -> Result<PairingOffer, RunError> {
    orbist_trace::skip!("Join input and returned credentials must never be traced");
    let Some(code) = input.strip_prefix("L.") else {
        return Ok(input.parse()?);
    };
    let invalid = || io::Error::other("invalid LAN pairing code");
    let payload = URL_SAFE_NO_PAD.decode(code).map_err(|_| invalid())?;
    let (secret, endpoint) = payload.split_at_checked(16).ok_or_else(invalid)?;
    let [hi, lo, octets @ ..] = endpoint else {
        return Err(invalid().into());
    };
    let ip = match octets.len() {
        4 => IpAddr::from(<[u8; 4]>::try_from(octets).map_err(|_| invalid())?),
        16 => IpAddr::from(<[u8; 16]>::try_from(octets).map_err(|_| invalid())?),
        _ => return Err(invalid().into()),
    };
    let address = SocketAddr::new(ip, u16::from_be_bytes([*hi, *lo]));
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret);
    let directory = state::directory(node.state.clone(), "worker")?;
    let device = remote::device_key(&directory)?;
    let worker = device.fingerprint()?;
    let tls = KeyedTransport::bind(
        Direct,
        remote::keyed(&worker, "worker"),
        device,
        Roster::default(),
        SocketAddr::from(([127, 0, 0, 1], 0)),
    )
    .await?;
    let mut channel = tls.dial_for_pairing(address).await?;
    let home = channel.peer().node_key.0.clone();
    let exchange = async {
        let tag = channel.receive().await?;
        verify(&key, "home", &home, &worker, &tag)?;
        channel
            .send(proof(&key, "worker", &home, &worker).as_ref().to_vec())
            .await?;
        let bytes = channel.receive().await?;
        let offer: PairingOffer = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
        if offer.home.identity.node_key.0 != home || offer.role != Role::Worker {
            return Err(io::Error::other("home fingerprint or worker role mismatch").into());
        }
        Ok::<_, RunError>(offer)
    };
    let offer = timeout(EXCHANGE, exchange)
        .await
        .map_err(|_| io::Error::other("LAN pairing timed out"))??;
    node.kind = NodeKind::Lan;
    node.name = Some(offer.device_name.clone());
    Ok(offer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_and_both_tls_fingerprints_are_enforced() {
        let key = hmac::Key::new(hmac::HMAC_SHA256, &[7; 16]);
        let at = Instant::now();
        let expires = at + OFFER_LIFETIME;
        let tag = proof(&key, "worker", "desk", "box");
        assert!(authorize(&key, "desk", "box", tag.as_ref(), expires, at));
        assert!(!authorize(
            &key,
            "desk",
            "box",
            tag.as_ref(),
            expires,
            expires
        ));
        assert!(!authorize(&key, "desk", "other", tag.as_ref(), expires, at));
        let reply = proof(&key, "home", "desk", "box");
        assert!(verify(&key, "home", "other", "box", reply.as_ref()).is_err());
        assert!(!authorize(&key, "desk", "box", reply.as_ref(), expires, at));
    }
}
