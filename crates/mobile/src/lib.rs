#[cfg(unix)]
mod companion;
pub mod outbox;
pub mod tls;
mod transport;

#[cfg(unix)]
pub use companion::{Host, write_private};
pub use transport::{Backend, Pair, VERSION, serve_connection};

use std::net::SocketAddr;

#[must_use]
pub fn fits_composer(text: &str) -> bool {
    orbist_trace::skip!("Pure length check on private composer text");
    text.encode_utf16().nth(20_000).is_none()
}

#[must_use]
pub fn join_link(addresses: &[SocketAddr], pin: &str, code: &str) -> String {
    let mut link = format!(
        "orbist://join?as=view&at={}&key={pin}&code={code}",
        addresses[0]
    );
    let also = addresses
        .iter()
        .skip(1)
        .take(8)
        .map(ToString::to_string)
        .collect::<Vec<_>>();
    if !also.is_empty() {
        link.push_str("&also=");
        link.push_str(&also.join(","));
    }
    link
}
