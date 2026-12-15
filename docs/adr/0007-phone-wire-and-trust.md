# ADR 0007 · Phone wire and trust

Status: accepted, 2026-12-15.

## Decision

The coordinator and the [Unix companion](../mobile.md#pair-with-a-computer) share the [native transport](../../crates/mobile/src/transport.rs). The coordinator uses its own durable state and service queue. The companion remains a separate human-operated conversation for testing and local use. Neither app needs a protocol adapter.

## Joining

The coordinator listens on the first local invitation, at startup with paired phones, or on an explicit `--phone-listen ADDRESS`. It announces `_orbist._tcp.local.` with the version and a short public key hint. Discovery supplies addresses only.

`InvitePhone` returns a QR-ready `orbist://join?as=view&at=HOST:PORT&key=PIN&code=CODE` link with up to eight comma-separated alternatives in `also`. The native clients reject routed `via` invitations for this flow. The pin and 32 random code bytes each encode to 43 base64url characters without padding. The coordinator stores a digest and a ten-minute expiry. Pairing consumes the invitation and records the phone in one commit. Revoke invalidates outstanding invitations.

Both ends prove possession of a P-256 key over TLS 1.3. The phone checks the SHA-256 digest of the computer’s DER SubjectPublicKeyInfo before sending the code. The computer uses the same calculation for the phone. The native host persists its private key at `phone/home-p256.key` with mode 0600 on Unix. Earlier P-384 files stay in place. Joining the native host requires its own invitation.

1. The phone probes HTTPS `GET /connection` and receives 426 without a WebSocket upgrade.
2. It sends `POST /pair` with `kind` set to `view`, the code, name and system (`ios` or `android`). A 201 response carries `kind` and the computer pin in `deviceId`. Both requests can share a connection.
3. A paired phone upgrades `/connection` to WebSocket. Its JSON hello has `t` set to `hello`, `as` set to `view`, its paired system and `protocolVersion` set to `16.0.0`. The welcome requests a reload. Calls use `invoke` with numeric `id`, `channel` and `args`. Results echo the ID. The host pushes updated cards and tasks.

On a tailnet the coordinator records the joining node ID from `whois` and rejects another known node. A LAN connection without a node identity still needs the paired private key. The coordinator checks the current grant on upgrade, invocation and delivery. `RemovePhone` and `leave` revoke access, including open sessions.

## Access and writes

The native welcome uses `access: full` to enable the composer. The [coordinator allowlist](../../crates/headless/src/phone/channels.rs) limits every handset to `Role::Phone` view data and fixed actions. A phone can inspect projects, tasks, activity, cards and move progress, send a message, answer a question, record a decision, steer, interrupt or continue a task, and manage its own push registration. Unknown channels fail closed. A phone cannot submit arbitrary local requests, manage workers or install updates.

The coordinator validates all photos before saving any under `phone/photos`. A message may include eight JPEG or PNG images of at most 4 MiB each. The keyed local request and engine ask receipt both include the paired phone’s pin. [ADR 0006](0006-headless-local-api.md) describes the transaction and receipt retention. Explicit message keys and card submission IDs survive reconnect. For requests without a durable key the host scopes the invoke ID to the socket. A fresh session can reuse numbers, so a newly composed identical message counts as a new action.

The [process test](../../crates/headless/tests/phone.rs) exercises the native join, access checks, read, write, replay and removal. The [drift gate](../../crates/headless/src/phone/fixtures.rs) consumes the kits’ shared [home, task and push fixtures](../../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/Fixtures). See [I07](../acceptance.md) for outstanding device journeys.

## Card pushes

A phone registers a push address, the relay's grant and a sealing key of its own for this computer. Each push is AES-256-GCM under that key, sent as the nonce, ciphertext and tag in base64url. The relay sees the address and the grant, never the words. A new card is pushed once. A card that leaves is withdrawn from phones that asked. A 410 or 403 forgets the registration, a 429 holds one phone for a minute and a 503 holds all of them. Nothing is retried.

`--phone-relay URL` names a relay: the computer posts JSON to `URL/v1/push` and `URL/v1/withdraw`, over https only (plain http for a loopback address), follows no redirect and waits ten seconds. Orbist hosts no relay, so without the flag nothing is sent. Letters between a phone and a computer it does not reach, holding pushes while someone is at a computer and withdrawing cards seen elsewhere are not built.
