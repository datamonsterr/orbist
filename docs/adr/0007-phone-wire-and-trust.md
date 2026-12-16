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

Phones treat HTTP 401 during upgrade and WebSocket close code 4401 as evidence of removal. Reserve those responses for a rejected pairing. If the coordinator cannot read its grants or is shutting down, refuse new work and end the connection as temporarily unavailable. Use HTTP 503 before upgrade or WebSocket close code 1012 on an open connection. A phone must retain its pairing and pending text through an ordinary restart. It can resume delivery only after a new authenticated welcome and a fresh board.

## Large replies

When the phone lists `frame-parts` in its hello, the computer can divide a large result or push into text messages. Send a `{"t":"parts","bytes":N}` header with the UTF-8 byte count of the complete JSON frame, then its pieces in order. End each piece on a character boundary. Finish one frame before starting the next. Both [Android](../../android/kit/src/main/kotlin/com/orbist/kit/PhoneFrame.kt) and [iOS](../../ios/Infinitary/InfinitaryKit/Sources/InfinitaryKit/PhoneFrame.swift) count the pieces as progress and reject a declared frame over 64 MiB. The coordinator and companion split payloads over 64 KiB into pieces of at most 32 KiB for clients that ask for parts. Other clients continue to receive one text message per frame.

## Scope and offline delivery

Use the [protocol 16 extensions](../mobile-plan.md#connecting-the-engine) only when the authenticated welcome advertises them. A protocol version, a computer name or an address cannot establish support. Keep the companion's conversation shared. For a scoped coordinator, reject malformed IDs. A saved project can disappear before the next board arrives. Return idle state and no last turn for that project so the phone can finish reconnecting. Refuse requests for its history and writes. Never widen a read or redirect work to Global.

One phone can rejoin the same computer with both TLS keys unchanged. The coordinator must bind `orbistPairingId` to the grant it checked for this socket. Give a new grant a different opaque ID. Never accept a client-supplied pairing ID as authorization, disclose the grant or use the ID to authenticate another connection.

An offline ask requires an explicit Queue action. Bind the text and key to the original phone, computer, pairing and destination. Protect pending text and bounded history on the device. On reconnect, check full access, both capabilities, the pairing and the current board before sending. Mark the entry uncertain durably before dispatch. Only a positive acknowledgement removes it automatically. A matching receipt must reject a change of payload or destination.

Dispatch queued asks one at a time in insertion order. This orders first attempts. If a reply is lost, the computer may already have accepted the request. On the next verified connection, leave that entry uncertain and continue with the remaining queued asks. Only a manual retry can send the uncertain entry again. It uses exactly the same key, destination and words. Reserve Copy to draft for terminal refusals so recovery cannot give an uncertain ask a second key. Discard removes a local record and cannot cancel a task.

An authenticated change to read-only access ends permission to deliver the old asks. Mark queued and uncertain entries refused and keep their words available for recovery. Restoring write access cannot revive them. A temporary disconnect or a missing capability pauses delivery. A phone removed from the coordinator loses read access too.

A changed identity stops the drain. Hold affected entries for local recovery without forwarding them, even after the original computer reconnects. On removal, forget, leave or a fresh join, purge the old pairing's entries, history and drafts. A late read or completion may never restore them. [Offline decisions, schedule changes and replay across authorities](../acceptance.md) require additional checks. A phone decision records an answer and confers no execution authority.

## Access and writes

The native welcome uses `access: full` to enable the composer. The [coordinator allowlist](../../crates/headless/src/phone/channels.rs) limits every handset to `Role::Phone` view data and fixed actions. A phone can inspect projects, tasks, activity, cards and move progress, send a message, answer a question, record a decision, steer, interrupt or continue a task, and manage its own push registration. Unknown channels fail closed. A phone cannot submit arbitrary local requests, manage workers or install updates.

The coordinator validates all photos before saving any under `phone/photos`. A message may include eight JPEG or PNG images of at most 4 MiB each. Scope both the keyed local request and the engine ask receipt to the phone pin and the authenticated grant. A new grant can reuse a key without inheriting the previous grant’s receipt. [ADR 0006](0006-headless-local-api.md) describes the transaction and receipt retention. Explicit message keys and card submission IDs survive reconnect. For requests without a durable key the host scopes the invoke ID to the socket. A fresh session can reuse numbers, so a newly composed identical message counts as a new action.

The [process test](../../crates/headless/tests/phone.rs) exercises the native join, access checks, read, write, replay and removal. The [drift gate](../../crates/headless/src/phone/fixtures.rs) consumes the kits’ shared [home, task and push fixtures](../../ios/Infinitary/InfinitaryKit/Tests/InfinitaryKitTests/Fixtures). See [I07](../acceptance.md) for outstanding device journeys.

## Card pushes

A phone registers a push address, the relay's grant and a sealing key of its own for this computer. Each push is AES-256-GCM under that key, sent as the nonce, ciphertext and tag in base64url. The relay sees the address and the grant, never the words. A new card is pushed once. A card that leaves is withdrawn from phones that asked. A 410 or 403 forgets the registration, a 429 holds one phone for a minute and a 503 holds all of them. Nothing is retried.

`--phone-relay URL` names a relay: the computer posts JSON to `URL/v1/push` and `URL/v1/withdraw`, over https only (plain http for a loopback address), follows no redirect and waits ten seconds. Orbist hosts no relay, so without the flag nothing is sent. Letters between a phone and a computer it does not reach, holding pushes while someone is at a computer and withdrawing cards seen elsewhere are not built.
