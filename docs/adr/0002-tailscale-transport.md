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

`TailscaleTransport` is generic over `TailnetNode` (listen, dial, whois), with two implementations.

- `SystemNode` uses the system `tailscaled` through a typed LocalAPI client for `status` and `whois`.
- `EmbeddedNode` is the built-in node on the official `tailscale` 0.7 crate. It keeps its keys in a key file, joins with `TS_AUTH_KEY` or reports the authorization URL, and resolves peers from its netmap.

## Identity

Both nodes derive identity the same way, so a pin made through one holds through the other.

- `node_key` is the Tailscale stable node ID. The WireGuard node public key rotates on reauthentication, so it cannot be pinned.
- `tailnet_id` is the tailnet's MagicDNS suffix and `device_name` is the first label of the node name. The built-in node exposes no stable tailnet ID, so neither backend uses it. A node name without a suffix is rejected.
- `tailnet_id` and `node_key` are pinned. The device name scopes a pairing credential and may change afterwards.
- Each device also holds an Ed25519 key and signs a fresh challenge with it on every session.
- The device pins the home from the pairing token and checks it before sending anything.

## Built-in node limitations

- The crate is pre-1.0 and calls itself work in progress, with no compatibility guarantee.
- NAT traversal is incomplete, so peers may be reached only through DERP relays, with higher latency and lower throughput.
- Private DERP relays, split DNS and subnet routes are not supported.
- Verified offline for identity and pinning, and on the real control plane only up to the authorization URL. Joining with an auth key and exchanging frames has not been exercised.
- Its dependencies need license exceptions in `deny.toml`: 0BSD, CDLA-Permissive-2.0 and Apache-2.0 with the LLVM exception.

## Consequences

- Renaming the tailnet changes `tailnet_id`, and every device must pair again.
- The system node needs a `tailscaled` with a TUN interface, because it binds the tailnet address.
- The LocalAPI is not a versioned public contract. The `ORBIST_TAILNET=1` test checks the fields used against the local daemon.
- A device shared in from another tailnet is refused.
