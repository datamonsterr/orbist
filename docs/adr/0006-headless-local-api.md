# 0006. The headless service owns agent runs and serves a local API

Work has to continue with the window closed, so the headless coordinator owns the run pump: it recovers runs at start, drives native agents, keeps sessions, records approvals and settles runs.

Local clients talk to it over `local.sock` in the state directory. The socket is mode 0600 and the service only serves peers with its own user id, so the operating system authenticates the caller. A loopback TCP port was rejected because any local account can reach it. Frames are a length prefix and JSON of the `LocalRequest` and `LocalReply` types in the protocol crate. `Watch` streams a new view whenever it changes.

The service handles device sessions, local requests and agent reports on one task, so only one of them changes the home at a time. A slow device session delays local requests until the session timeout.

The desktop is a client. It connects to the service on this computer and otherwise starts `orbist --headless` on the configured tailnet node, falling back to a loopback node and saying why, or on a loopback node when none is configured. It reads with `Records` and writes with typed requests, each naming one edit that the service applies to what it holds. No request writes a named record.

One thread in the desktop owns the socket calls and keeps a copy of the view and records, so the window never waits for the service. When the service stops answering, the window says so and the thread reconnects or starts it again with backoff, which also lets a service manager bring it back first. `Shutdown` stops the service so a retry can start it on the tailnet again.

The desktop keeps each write in `outbox.json` until the service has answered it, so quitting loses none. A write that is not idempotent goes as `Keyed`, and the service applies a key at most once. The service holds back everything a keyed write stores and commits it with the key in one store transaction, so a crash leaves both or neither.

The service keeps the last 256 applied keys and drops older ones in the same transaction. A desktop sends its outbox in order and waits for each answer, so only the first unanswered entry can have been applied already. A replay is therefore recognised unless other clients wrote 256 keyed requests while that desktop was closed. The bound is a count because an outbox entry can wait through any length of time.

A write the desktop gives up on after five failed calls, and a refused write that carries typed words the composer cannot take back, stay in `outbox.json` until the person retries or discards them. A retry reuses the key, so it applies once while the key is among the last 256.

Pending approvals are stored with the home. A restarted agent that asks for the same thing gets the same approval, and a decision made while no agent waits applies once to the next matching ask.

Windows uses a named pipe with a random name that the service writes to `local.pipe` in the state directory, so another user cannot claim the name in advance. The pipe grants access to its owner only and refuses remote clients. Safe bindings for the security descriptor come from [`interprocess`](https://crates.io/crates/interprocess) (Apache-2.0; its `doctest-file` and `recvmsg` dependencies are 0BSD exceptions in `deny.toml`). The `platform-windows` and `platform-macos` CI jobs build, lint and test the headless crates on real runners. Neither job has run yet.

`orbist-headless mcp --agent <task>` serves the Orbist actions over stdio with the official [`rmcp`](https://crates.io/crates/rmcp) SDK (Apache-2.0). It is a client of the local API, because only one process can open the home. The service, not the MCP process, decides which tools an agent is offered and refuses the rest.

The service names that command in every native launch: `--mcp-config` for Claude, `mcp_servers` overrides for Codex and `mcpServers` in the ACP session. Claude gets `approval_request` pre-allowed so asking for approval does not itself need approval; the other actions stay under the harness permission mode. Pi takes no MCP servers.
