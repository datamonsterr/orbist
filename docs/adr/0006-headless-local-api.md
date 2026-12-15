# 0006. The headless service owns agent runs and serves a local API

Work has to continue with the window closed, so the headless coordinator owns the run pump: it recovers runs at start, drives native agents, keeps sessions, records approvals and settles runs.

Local clients talk to it over `local.sock` in the state directory. The socket is mode 0600 and the service only serves peers with its own user id, so the operating system authenticates the caller. A loopback TCP port was rejected because any local account can reach it. Frames are a length prefix and JSON of the `LocalRequest` and `LocalReply` types in the protocol crate. `Watch` streams a new view whenever it changes.

The service handles device sessions, local requests and agent reports on one task, so only one of them changes the home at a time. A slow device session delays local requests until the session timeout.

The desktop is a client. It connects to the service on this computer and otherwise starts `orbist --headless`, on the configured tailnet node or else on a loopback node. It reads settings with `Records` and writes them with `Apply`, which names the engine's settings operations and is refused unless it carries the revision that was read. Secrets, device revocation, sign-ins and integrations have their own requests, and `Apply` cannot reach them. The remaining settings writes move to typed requests later.

Pending approvals are stored with the home. A restarted agent that asks for the same thing gets the same approval, and a decision made while no agent waits applies once to the next matching ask.

Windows uses a named pipe with a random name that the service writes to `local.pipe` in the state directory, so another user cannot claim the name in advance. The pipe grants access to its owner only and refuses remote clients. Safe bindings for the security descriptor come from [`interprocess`](https://crates.io/crates/interprocess) (Apache-2.0; its `doctest-file` and `recvmsg` dependencies are 0BSD exceptions in `deny.toml`). The Windows path is compile-checked and has never run.

`orbist-headless mcp --agent <task>` serves the Orbist actions over stdio with the official [`rmcp`](https://crates.io/crates/rmcp) SDK (Apache-2.0). It is a client of the local API, because only one process can open the home. The service, not the MCP process, decides which tools an agent is offered and refuses the rest.

The service names that command in every native launch: `--mcp-config` for Claude, `mcp_servers` overrides for Codex and `mcpServers` in the ACP session. Claude gets `approval_request` pre-allowed so asking for approval does not itself need approval; the other actions stay under the harness permission mode. Pi takes no MCP servers.
