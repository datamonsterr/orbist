use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};

use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkScope {
    Loopback,
    PrivateLan,
    Tailscale,
    Public,
    Unusable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteKind {
    DirectLan,
    Tailscale,
    SshTunnel,
    EncryptedRelay,
    PublicDirect,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum RouteCandidate {
    Direct {
        address: SocketAddr,
    },
    Tailscale {
        address: SocketAddr,
    },
    Ssh {
        server: SocketAddr,
        host_key: String,
    },
    EncryptedRelay {
        url: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteAssessment {
    pub kind: RouteKind,
    pub scope: NetworkScope,
    pub allowed: bool,
    pub reason: String,
    pub guidance: String,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RouteGuidanceError {
    #[error("home fingerprint pin must be a valid 32-byte URL-safe base64 key")]
    InvalidHomePin,
    #[error("no allowed network route is available for unattended enrollment")]
    NoAllowedRoute,
}

#[must_use]
pub fn classify_ip(ip: IpAddr) -> NetworkScope {
    orbist_trace::skip!(
        "classify_ip is a pure decision or conversion and the caller records the outcome"
    );
    match ip {
        IpAddr::V4(v4) => classify_v4(v4),
        IpAddr::V6(v6) => classify_v6(v6),
    }
}

fn classify_v4(ip: Ipv4Addr) -> NetworkScope {
    orbist_trace::skip!(
        "classify_v4 is a pure decision or conversion and the caller records the outcome"
    );
    if ip.is_unspecified() || ip.is_link_local() || ip.is_multicast() || ip.is_broadcast() {
        return NetworkScope::Unusable;
    }
    if ip.is_loopback() {
        return NetworkScope::Loopback;
    }
    if matches!(ip.octets(), [100, 64..=127, _, _]) {
        return NetworkScope::Tailscale;
    }
    if ip.is_private() {
        return NetworkScope::PrivateLan;
    }
    NetworkScope::Public
}

fn classify_v6(ip: Ipv6Addr) -> NetworkScope {
    orbist_trace::skip!(
        "classify_v6 is a pure decision or conversion and the caller records the outcome"
    );
    if ip.is_unspecified() || ip.is_multicast() || ip.is_unicast_link_local() {
        return NetworkScope::Unusable;
    }
    if ip.is_loopback() {
        return NetworkScope::Loopback;
    }
    let segments = ip.segments();
    if segments[0] == 0xfd7a && segments[1] == 0x115c && segments[2] == 0xa1e0 {
        return NetworkScope::Tailscale;
    }
    if ip.is_unique_local() {
        return NetworkScope::PrivateLan;
    }
    NetworkScope::Public
}

fn valid_relay_url(raw: &str) -> bool {
    orbist_trace::skip!(
        "valid_relay_url is a pure decision or conversion and the caller records the outcome"
    );
    let trimmed = raw.trim();
    let Some(rest) = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("wss://"))
    else {
        return false;
    };
    if rest.is_empty() || rest.contains('@') || rest.contains('?') || rest.contains('#') {
        return false;
    }
    let authority = rest.split('/').next().unwrap_or("");
    let host = authority.split(':').next().unwrap_or("");
    !host.is_empty()
        && host.len() <= 253
        && host != "localhost"
        && host.parse::<IpAddr>().is_err()
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
}

#[must_use]
pub fn valid_home_pin(pin: &str) -> bool {
    orbist_trace::skip!(
        "valid_home_pin is a pure decision or conversion and the caller records the outcome"
    );
    URL_SAFE_NO_PAD
        .decode(pin.trim())
        .is_ok_and(|bytes| bytes.len() == 32)
}

fn assess_direct(address: SocketAddr) -> RouteAssessment {
    orbist_trace::skip!(
        "assess_direct is a pure decision or conversion and the caller records the outcome"
    );
    let scope = classify_ip(address.ip());
    if address.port() == 0 || scope == NetworkScope::Unusable {
        return RouteAssessment {
            kind: RouteKind::DirectLan,
            scope: NetworkScope::Unusable,
            allowed: false,
            reason: "direct address is not routable".to_owned(),
            guidance: "Provide a reachable private LAN address with a non-zero port, or use Tailscale, pinned SSH, or an authorized encrypted relay.".to_owned(),
        };
    }
    match scope {
        NetworkScope::Loopback | NetworkScope::PrivateLan => RouteAssessment {
            kind: RouteKind::DirectLan,
            scope,
            allowed: true,
            reason: "pinned direct LAN route".to_owned(),
            guidance: "Direct LAN enrollment is allowed with home fingerprint pinning.".to_owned(),
        },
        NetworkScope::Tailscale => RouteAssessment {
            kind: RouteKind::Tailscale,
            scope,
            allowed: true,
            reason: "pinned Tailscale route".to_owned(),
            guidance: "Tailscale enrollment is allowed with home fingerprint pinning.".to_owned(),
        },
        NetworkScope::Public => RouteAssessment {
            kind: RouteKind::PublicDirect,
            scope,
            allowed: false,
            reason: "direct public IP exposure is disallowed by default".to_owned(),
            guidance: "Do not expose a direct home port on a public IP. Use an authorized encrypted relay, Tailscale, or a pinned SSH tunnel (--ssh with --ssh-host-key) instead.".to_owned(),
        },
        NetworkScope::Unusable => RouteAssessment {
            kind: RouteKind::DirectLan,
            scope,
            allowed: false,
            reason: "direct address is unusable".to_owned(),
            guidance: "Choose a private LAN, Tailscale, pinned SSH, or encrypted relay route."
                .to_owned(),
        },
    }
}

fn assess_ssh(server: SocketAddr, host_key: &str) -> RouteAssessment {
    orbist_trace::skip!(
        "assess_ssh is a pure decision or conversion and the caller records the outcome"
    );
    let scope = classify_ip(server.ip());
    if server.port() == 0 || scope == NetworkScope::Unusable {
        return RouteAssessment {
            kind: RouteKind::SshTunnel,
            scope: NetworkScope::Unusable,
            allowed: false,
            reason: "SSH server address is not usable".to_owned(),
            guidance:
                "Specify a reachable SSH server address and port together with its pinned host key."
                    .to_owned(),
        };
    }
    if host_key.trim().is_empty() {
        return RouteAssessment {
            kind: RouteKind::SshTunnel,
            scope,
            allowed: false,
            reason: "SSH route is missing a pinned host key".to_owned(),
            guidance: "Pin the SSH server host key before enrolling over SSH so the worker cannot be redirected on a public network.".to_owned(),
        };
    }
    RouteAssessment {
        kind: RouteKind::SshTunnel,
        scope,
        allowed: true,
        reason: "pinned SSH tunnel route".to_owned(),
        guidance: "SSH tunnel enrollment is allowed on private and public networks with both the SSH host key and home fingerprint pinned.".to_owned(),
    }
}

#[must_use]
pub fn assess_route(candidate: &RouteCandidate) -> RouteAssessment {
    orbist_trace::skip!(
        "assess_route is a pure decision or conversion and the caller records the outcome"
    );
    match candidate {
        RouteCandidate::Direct { address } => assess_direct(*address),
        RouteCandidate::Tailscale { address } => {
            let scope = classify_ip(address.ip());
            if address.port() == 0 || scope != NetworkScope::Tailscale {
                RouteAssessment {
                    kind: RouteKind::Tailscale,
                    scope,
                    allowed: false,
                    reason: "address is outside the Tailscale range".to_owned(),
                    guidance: "Use the coordinator's Tailscale IP (100.64.0.0/10 or fd7a:115c:a1e0::/48) with a non-zero port.".to_owned(),
                }
            } else {
                RouteAssessment {
                    kind: RouteKind::Tailscale,
                    scope,
                    allowed: true,
                    reason: "pinned Tailscale route".to_owned(),
                    guidance: "Tailscale enrollment is allowed without exposing public ports."
                        .to_owned(),
                }
            }
        }
        RouteCandidate::Ssh { server, host_key } => assess_ssh(*server, host_key),
        RouteCandidate::EncryptedRelay { url } => {
            if valid_relay_url(url) {
                RouteAssessment {
                    kind: RouteKind::EncryptedRelay,
                    scope: NetworkScope::Public,
                    allowed: true,
                    reason: "authorized end-to-end encrypted relay route".to_owned(),
                    guidance: "Encrypted relay enrollment is allowed on public networks without a VPN while preserving end-to-end pinning to the home key.".to_owned(),
                }
            } else {
                RouteAssessment {
                    kind: RouteKind::EncryptedRelay,
                    scope: NetworkScope::Unusable,
                    allowed: false,
                    reason: "relay URL must use https:// or wss:// with a valid hostname"
                        .to_owned(),
                    guidance: "Configure an authorized https:// or wss:// relay endpoint without embedded credentials.".to_owned(),
                }
            }
        }
    }
}

pub fn plan_enrollment_routes(
    home_pin: &str,
    candidates: &[RouteCandidate],
) -> Result<Vec<RouteAssessment>, RouteGuidanceError> {
    orbist_trace::skip!(
        "plan_enrollment_routes is a pure decision or conversion and the caller records the outcome"
    );
    if !valid_home_pin(home_pin) {
        return Err(RouteGuidanceError::InvalidHomePin);
    }
    let assessments: Vec<RouteAssessment> = candidates.iter().map(assess_route).collect();
    if !assessments.iter().any(|item| item.allowed) {
        return Err(RouteGuidanceError::NoAllowedRoute);
    }
    Ok(assessments)
}
