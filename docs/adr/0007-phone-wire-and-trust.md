# ADR 0007 · Phone wire and trust

Status: accepted, 2026-12-15.

## Scope

This is the computer's half of [I07](../product.md#i07), built so the iOS and Android apps have one tested contract. It covers Phase 0 and Phase 1 of the pinned phone parity documents. Later phases need a separately approved plan.

## Listener

The coordinator serves phones only when started with `--phone-listen ADDRESS`. The listener is off otherwise. Frames are a four-byte big-endian length and JSON of `PhoneRequest` and `PhoneReply`, as on the local socket. A connection starts with `join` or `hello`, then asks one thing at a time. `watch` turns the connection into a stream of views.

HTTP and WebSocket were not used. Both apps can frame length-prefixed JSON over their platform TLS sockets, and the service needs no server library.

## Trust

- The computer holds one self-signed certificate, made with `rcgen` and kept in `phone/` under the state directory with mode 0600. Its identity is the SHA-256 of the certificate's SubjectPublicKeyInfo, not its name or dates.
- The connection is TLS 1.3 only, with `rustls` and its `aws-lc-rs` provider, which the workspace already builds. The phone trusts exactly the pinned public key.
- The phone presents its own self-signed certificate. The handshake proves it holds the key, and the computer knows the phone by the SHA-256 of that public key.
- On a tailnet the computer also records the phone's node ID from `whois` when it joins, as [ADR 0002](0002-tailscale-transport.md) does for devices. A later connection from another node is refused. A connection that `whois` cannot name, as on a LAN, rests on the client key.

The same pinned TLS runs on a tailnet and on a LAN, so each app has one transport.

## Joining

`InvitePhone` on the local socket returns `orbist://join?v=1&pin=…&code=…&addr=…`. A QR code and a pasted link carry that same text. The code is 16 random bytes, stored hashed, used once and dead after ten minutes. A wrong pin ends the connection before the phone sends the code.

An address found nearby or typed by hand is only a place to try. It never supplies a pin, so joining still needs the link.

While the phone listener is open the computer announces `_orbist-phone._tcp.local.` over mDNS with `v` and `id`, the first 16 characters of its pin. `id` only lets a phone tell which announcement belongs to its link; the phone still checks the whole pin. The announcement carries no computer name, account or code. The listener opens at the first invite and stays open while a phone is paired. Revoke ends every unused invite.

`RemovePhone` or the phone's `leave` forgets it. An open connection is refused at its next request.

## What a phone may do

A phone has `Role::Phone`, which has view access. It reads cards, tasks, activity, the project filter and home-move progress. It makes only the Phase 1 changes: answer, decide, message with photos, steer, stop and continue. Each becomes the matching local request, so it passes the same checks, and each carries a key that the service stores in the same transaction as the change ([ADR 0006](0006-headless-local-api.md)). Keys are scoped by phone. A replay answers `done` without repeating the change.

`stop` kills the running agent process. `steer` writes to the task's durable inbox. A message holds at most eight JPEG or PNG photos of 4 MiB, which are saved under `phone/photos` and named in the message.

## Versions

The phone wire has its own version, now 1. The computer accepts the versions in `PHONE_WINDOW` and answers `update` to any other. It is separate from the fleet wire, whose window is for computers.

The fixtures under `fixtures/phone/v1` are generated from the Rust types. A test fails when they drift. The Kotlin and Swift kits still need to replay them and open the sealed examples with the key beside each. The [native apps](../mobile.md) currently pair with the separate Rust companion.

## Card pushes

A phone registers a push address, the relay's grant and a sealing key of its own for this computer. Each push is AES-256-GCM under that key, sent as the nonce, ciphertext and tag in base64url. The relay sees the address and the grant, never the words. A new card is pushed once. A card that leaves is withdrawn from phones that asked. A 410 or 403 forgets the registration, a 429 holds one phone for a minute and a 503 holds all of them. Nothing is retried.

`--phone-relay URL` names a relay: the computer posts JSON to `URL/v1/push` and `URL/v1/withdraw`, over https only (plain http for a loopback address), follows no redirect and waits ten seconds. Orbist hosts no relay, so without the flag nothing is sent. Letters between a phone and a computer it does not reach, holding pushes while someone is at a computer and withdrawing cards seen elsewhere are not built.
