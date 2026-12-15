# ADR 0008 · LAN and SSH paths

Status: accepted, 2026-12-15.

## Context

[ADR 0002](0002-tailscale-transport.md) takes a peer's identity from Tailscale. A LAN or an SSH tunnel names no one, so the peer has to prove its identity itself.

## Decision

`KeyedTransport` in `orbist-net` carries the same framed connections over mutual TLS 1.3.

- Each device holds one self-signed certificate. Its identity is the SHA-256 of the public key, as for phones in [ADR 0007](0007-phone-wire-and-trust.md). Names and dates are ignored.
- A `Roster` maps a trusted key fingerprint to the `PeerIdentity` already pinned for that device. An unknown key is refused, and forgetting a fingerprint refuses the next connection.
- `Direct` dials TCP, which is the LAN path.
- `SshTunnel` opens a `direct-tcpip` channel through an SSH server with [`russh` 0.66](https://crates.io/crates/russh) and runs the same TLS inside it. The SSH host key is pinned by its SHA-256 fingerprint and the client signs in with a public key. SSH grants reachability; the Orbist key still decides who answered.

A system `ssh` process was not used, because its host key and prompt handling depend on the user's configuration.

## Limits

- Node-to-node traffic in the headless service still uses only the Tailscale and loopback backends.
- A desktop on another computer does use these paths. `request-desktop` on the home queues a fingerprint and role for Settings → Devices. The link it prints grants nothing until the home approves that exact request. The direct command `allow-desktop` records its key fingerprint and role on the home and prints a link with the home's fingerprint and addresses. The home serves the local API to it on port 47625, and `remote` on the desktop proxies it on the usual local socket. A tailnet address works through this path when the system Tailscale is running.
- The SSH path is chosen with `remote-join --ssh`; the window does not offer it.
- Encrypted SSH private keys, agent sign-in and RSA keys are not supported.
- A new session is opened for every dial.
