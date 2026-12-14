# ADR 0002 · Tailscale transport

Status: accepted, 2026-12-15.

## Options checked

| Option | Finding |
| --- | --- |
| [`tailscale` 0.7.1](https://crates.io/crates/tailscale) ([tailscale-rs](https://github.com/tailscale/tailscale-rs)) | Official embedded node. Its README still calls it work in progress, with caveats that include incomplete NAT traversal and fallback to DERP relays. |
| [`tailscale-localapi` 0.6.0](https://crates.io/crates/tailscale-localapi) | LocalAPI client. Its `Whois` and `Status` types omit the tailnet ID, so it cannot reject a node from another tailnet. |
| [`libtailscale` 0.2.2](https://crates.io/crates/libtailscale) | Binding to the Go library. Needs a Go toolchain to build. |
| Typed LocalAPI client on `hyper` | Reads only the fields identity pinning needs. |

## Decision

`orbist-net` talks to the system `tailscaled` through its own typed client for `status` and `whois` over `/var/run/tailscale/tailscaled.sock`. `TailscaleTransport` is generic over `TailnetNode` (listen, dial, whois). `SystemNode` is the only implementation today. A built-in node based on `tailscale` implements the same trait when that crate is ready for it.

## Identity

- `PeerIdentity.node_key` holds the Tailscale stable node ID. The WireGuard node public key rotates on reauthentication, so it cannot be pinned.
- `tailnet_id` is the stable tailnet ID and `device_name` is the MagicDNS host label. A response without a tailnet ID is rejected.
- `tailnet_id` and `node_key` are pinned. The device name scopes a pairing credential and may change afterwards.
- Each device also holds an Ed25519 key and signs a fresh challenge with it on every session.
- The device pins the home from the pairing token and checks it before sending anything.

## Consequences

- `tailscaled` must run with a TUN interface, because `SystemNode` binds the tailnet address.
- The LocalAPI is not a versioned public contract. The `ORBIST_TAILNET=1` test checks the fields used against the local daemon.
- A device shared in from another tailnet is refused.
