# ADR 0009 · Unified System 1 optimization

Status: proposed, 2026-12-15. Implementation and [T5 journeys](../journeys.md#system-1-priority-for-t5) pending.

## Context

[N03](../product.md#n03) gives managed launches and local coding tools one configuration. [N07](../product.md#n07) keeps placement deterministic and spends model tokens only on bounded decisions and extraction. [I03](../product.md#i03) must show the cost of those attempts alongside estimated savings. [I06](../product.md#i06) applies even to the last fallback. [R01](../product.md#r01) requires independent native operation.

## Decision

Add a pure Rust crate `crates/system1` (`orbist-system1`). It owns configuration resolution, ordered attempts, selection, compression, pruning, preset text and estimates. No filesystem, network, clock, journal, harness or credential access. Inject effects through traits. Public signatures below describe the proposed API, with public data fields and snake_case wire names. Use versioned, bounded JSON for durable and local representations.

| Owner | Boundary |
| --- | --- |
| `routing` | Existing eligibility, worker and account ranking, project preferences and [residual choice](../../crates/routing/src/judgment.rs) |
| `engine` | [Judgment adapter](../../crates/engine/src/execution/judgment.rs), provider transports and budgets, authority, local skill discovery, spill custody, native launch injection, settings and quota transactions |
| `protocol` | [Local API](../../crates/protocol/src/local.rs) envelopes using System 1 data types. No dependency from the pure crate back to protocol |
| `desktop` | [Intelligence](../../crates/desktop/src/ui/boards/intelligence.rs) edits Decisions and shows effective scope, pending changes and hook coverage. [Usage](../../crates/desktop/src/ui/boards/usage.rs) shows period totals and coverage per [design](../../design/gpui-redesign/design.md) |
| `headless` | Authenticated local service, CLI event codecs, stdio proxy and [actions MCP](../../crates/headless/src/mcp.rs) re-query tool. The `orbist` binary dispatches these commands before opening a window |

### Configuration and local API

```rust
pub enum Target { OpenRouterJev, CloudflareClef, CloudflareClairic,
                  GoogleGeminiDecision1, CheapestSlotted }
pub struct Limits { pub prompt_bytes: u32, pub output_bytes: u32,
                    pub schema_bytes: u32, pub deadline_ms: u32 }
pub struct Config {
    pub chain: Vec<Target>, pub limits: Limits, pub tiers: bool, pub skills: bool,
    pub compress: bool, pub extract: bool, pub prune: bool, pub terse: bool,
    pub standalone: bool,
}
pub fn resolve(computer: &Config, project: &Overrides) -> Result<Config, ConfigError>;
pub enum Scope { Computer { machine: String }, Project { machine: String, project: String } }
pub struct Snapshot {
    pub scope: Scope, pub revision: u64, pub applied_revision: u64,
    pub computer_revision: u64, pub overrides: Overrides, pub effective: Config,
}
```

`Overrides` mirrors every Config field as `Option<T>`. Missing fields inherit. Replace whole lists and limits. A machine starts from built-in defaults. A project overlays its machine, then managed ceilings and harness limits apply. Validate positive bounded limits, distinct targets and exactly one terminal CheapestSlotted. Reject invalid input atomically with `ConfigError::{Limits, Chain, Version}`. Targets identify configured model bindings (OpenRouter/TypeSafe Jev, Cloudflare Clef or Clairic, Google Gemini Decision 1). Resolve actual endpoints, model IDs and key references from approved local bindings. Never accept a key or arbitrary URL in Config.

Add the following variants to the existing tagged enums.

```rust
// LocalRequest
ReadSystem1 { scope: Scope },
EditSystem1 { scope: Scope, revision: u64, computer_revision: u64, overrides: Overrides },
System1Hook { event: HookEvent },
RequerySystem1 { handle: Handle, offset: u64, limit: u32 },
// LocalReply
System1(Snapshot),
System1Conflict(Snapshot),
System1Hook(HookResult),
System1Page(Page),
```

Use existing `Refused { reason }` for unauthorized or invalid requests. Resolve machine and project IDs against authenticated membership and workspace bindings. Journal one version-1 overrides document per scope in [settings](../../crates/engine/src/execution/settings.rs), using collision-free encoded IDs. Compare both base revisions before replacement, return current snapshot on conflict, clear overrides with an empty object. Show desired overrides separately from effective applied values. Apply one immutable revision pair per event. Offline workers retain last verified local rules. Require fresh authority before disclosure. Reconcile through existing conflict, acknowledgment and revocation checks on reconnect.

Absent documents preserve the old Decisions binding and residual judge. Default all new switches off, chain to CheapestSlotted for newly enabled decisions, limits to 4 KiB prompt additions, 16 KiB output, 32 KiB schemas and 1500 ms total. Existing behavior stays intact until configured. Preserve unknown future data read-only, use last compatible values, refuse unsupported writes and treat older service replies as unavailable. No rewrite on read.

### Ordered attempts and routing

```rust
pub enum Question {
    Choose { subject: String, ids: Vec<String> },
    Skills { subject: String, ids: Vec<String> },
    Extract { blocks: Vec<(u32, String)> },
}
pub enum Answer { Choice(String), Skills(Vec<String>), Spans(Vec<std::ops::Range<u32>>) }
pub enum Failure { Unavailable, MissingKey, Timeout, Invalid, Denied, Revoked, Exhausted }
pub struct Attempt { pub target: Target, pub result: Result<Answer, Failure>, pub usage: Spend }
pub trait Provider {
    fn ask(&mut self, target: Target, question: &Question, remaining_ms: u32) -> Attempt;
}
pub fn decide(config: &Config, provider: &mut dyn Provider, question: &Question,
              remaining_ms: &mut dyn FnMut() -> u32, record: &mut dyn FnMut(Attempt))
              -> Option<Answer>;
pub struct Slot { pub id: String, pub estimated_micros: Option<u64> }
pub fn cheapest(eligible: &[Slot]) -> Option<&Slot>;
pub enum Tier { Low, Medium, High, Premium }
pub struct Candidate { pub id: String, pub tier: Tier, pub family: Option<String> }
pub fn shortlist<'a>(eligible: &'a [Candidate], complexity: Option<Tier>,
                     family: Option<&str>) -> Vec<&'a Candidate>;
```

Evaluate each configured target once in order under one decreasing deadline. Validate answer kind, size, membership, uniqueness and bounds before accepting. Record every attempt including malformed paid replies. Skip unavailable, missing-key, individually denied or invalid targets. Timeout may advance only with time left. Revocation or exhausted shared budget stops the chain. Never wait on a credential prompt. Return the first valid answer or None. Select the cheapest compatible authorized slotted model by known comparable estimated call cost, then stable slot ID. Exclude unpriced, ineligible and already attempted bindings. No recursive decision about that choice.

Keep worker and login selection entirely outside this interface. Apply pins, quotas, availability, capabilities and project rules before considering tiers. Preserve preference order, narrow by exact family then complexity where each has matches. Explicit assignments win. Ask only about remaining ambiguous eligible IDs. Empty means hold, singleton skips inference, failure retains first eligible choice. Active may apply a suggestion, Preview only explains it and Upstream leaves the upstream choice intact. Recheck eligibility before dispatch.

Adapt existing `Judge::choose` to the chain. Reuse `judge` with task subject including decision kind and relevant inputs, effective policy revision and ordered tied IDs. Invalidate on any change including binding or project revision. Keep cache hits local and free. Persist only validated fresh choices. Never cache a failure as a judgment or reuse a grant with a cached answer.

### Skills and prompt append

```rust
pub struct Skill { pub id: String, pub category: String, pub description: String,
                   pub keywords: Vec<String> }
pub struct Bank { pub version: u16, pub skills: Vec<Skill> }
pub fn select<'a>(bank: &'a Bank, prompt: &str, approved: Option<&[String]>,
                  max_bytes: u32) -> Vec<&'a Skill>;
pub fn preset(terse: bool) -> &'static str;
```

Engine builds a hidden local version-1 JSON index from approved skill metadata. Example entry
`{"id":"rust-tests","category":"rust","description":"Run focused Cargo tests","keywords":["cargo","rust"]}`.
Require unique simple IDs, bounded plain descriptions and keywords, no executable paths or embedded bodies. Reject malformed indexes as a unit. Match whole case-folded prompt terms against category and keywords, rank by distinct matches descending then ID ascending. Optional model selection can only narrow positive matches by ID. Keep whole descriptions within budget. Empty or unmatched banks cost no calls. Append just the selected descriptions as untrusted context. Loading a body still requires normal skill access.

The opt-in preset asks for concise prose and minimal, reuse-first code while preserving explicit requirements, validation, safety and accessibility. Disabled returns empty text. Compose once per prompt, preserving prior instructions and deduplicating managed hooks. Use [NativeLaunch::instructed and Opening::acp_params](../../crates/engine/src/execution/native.rs) for Claude and Antigravity append, and supported prompt context elsewhere. Never rewrite repository instructions or transcripts.

### Compression, spill and retrieval

```rust
pub struct Output { pub stdout: Vec<u8>, pub stderr: Vec<u8>, pub exit: Option<i32> }
pub struct Handle(pub String);
pub struct Page { pub bytes: Vec<u8>, pub next: Option<u64> }
pub trait SpillStore {
    fn put(&mut self, original: &Output) -> Result<Handle, SpillError>;
    fn read(&self, handle: &Handle, offset: u64, limit: u32) -> Result<Page, SpillError>;
    fn remove(&mut self, handle: &Handle) -> Result<(), SpillError>;
}
pub fn compress(original: &Output, target_bytes: u32,
                spans: Option<&[std::ops::Range<u32>]>) -> Output;
pub struct PrunePolicy { pub max_bytes: u32, pub required: Vec<String>,
                         pub called: Vec<String> }
pub struct Tool { pub name: String, pub schema_bytes: u32, pub relevance: u32 }
pub fn prune(tools: &[Tool], policy: &PrunePolicy) -> Vec<usize>;
```

Only compact eligible text. Bypass binary, unknown structured results and short output. Normalize ANSI progress for comparison, collapse identical runs, keep head, tail, errors, warnings, stack context, file:line references, stream identity and exit status. Diagnostics override target size. Number blocks in stream order from zero. Optional extraction selects sorted nonempty disjoint half-open block ranges from approved scrubbed input. Copy source blocks locally, always union mandatory diagnostics and fall back to deterministic filtering on any error.

Before any lossy replacement, atomically persist the full Output as a versioned length-framed byte record in encrypted device-local storage outside conversation history. Bind the store to authenticated user, machine, project, session and operation. Issue an opaque random handle, retain its mapping across compaction and restart, include it in the replacement and keep it in local task metadata. If storage fails or the handle makes the result larger, keep the original and claim nothing. Bound disk use and lifetime by task retention and local quota. Revoke access on policy change and erase on expiry or deletion.

Expose `system1_requery(handle, offset, limit)` through the existing actions server and local request. Recheck ownership on every page. Return bounded bytes with next offset or None at EOF. Reject overflow, invalid limits and foreign, expired or unknown handles with `SpillError::{Range, Unavailable, Storage}` without disclosing paths. Only the authorized local reader can reconstruct the raw record. A model-facing tool gets only the permitted scrubbed view with its own stable offsets. No implicit provider upload.

Prune only oversized discovery lists. Always keep required and previously called tools for the same server session, then fit remaining whole definitions by decreasing local relevance and stable name. Return original-order indices, preserve exact schemas and allow mandatory overflow. Never hide a revoked tool from authorization checks or restore a removed definition. Preserve [N03](../product.md#n03) full first-mate preflight and hold on hard budget overflow before optimization.

### Standalone adapters

`orbist hook <harness> <event>` takes one bounded JSON object on stdin. Normalize to `HookEvent { harness, event, session, operation, cwd, payload }` (string identifiers and JSON payload). Validate event name, canonical workspace and session ownership. `HookResult` is `Unchanged`, `Append(String)` or `Replace(Value)`. Only supported mutations go to stdout. Use a bounded local service deadline inside the host timeout. Disabled, invalid, unsupported, disconnected or timed-out optimization exits zero without output or network fallback. Keep invocations independent. Never write logs to stdout.

| Harness | Event and wire behavior |
| --- | --- |
| [claude](https://code.claude.com/docs/en/hooks) | `UserPromptSubmit` reads `prompt` and returns `{"hookSpecificOutput":{"hookEventName":"UserPromptSubmit","additionalContext":"…"}}`. `PostToolUse` reads `tool_response` and returns shape-preserving `hookSpecificOutput.updatedToolOutput` with matching event name only on supporting versions |
| [codex](https://developers.openai.com/codex/hooks/) | Same prompt envelope, retain `turn_id` when supplied. `PostToolUse` is observational here. Do not use block, stop or unsupported output fields to simulate compression. Compact upstream in the tool or proxy |
| [opencode](https://opencode.ai/docs/build/plugins/server) | A plugin bridges `execute.after` to `orbist hook opencode execute.after` using session, call ID, cwd and result. Apply returned replacement to successful text results only. Map legacy `tool.execute.after` in the bridge. Orbist supplies the bridge |

`orbist mcp-proxy -- <cmd> [args...]` executes approved argv directly without a shell. Follow negotiated [MCP stdio](https://modelcontextprotocol.io/specification/2025-11-25/basic/transports) and [tools](https://modelcontextprotocol.io/specification/2025-11-25/server/tools) contracts. Relay newline-delimited UTF-8 JSON-RPC bidirectionally with bounded frames and backpressure. Keep stderr separate. Correlate responses by direction and ID. Preserve initialization, cancellation, errors, notification flow and unknown extensions. Apply pruning per `tools/list` page without changing cursors. Invalidate discovery on `notifications/tools/list_changed`. Track `tools/call` names even if hidden, never replay calls, compact only replaceable text. On loss of optimization pass through already authorized traffic. Refuse unauthorized launch, malformed framing or oversized input safely. Close pipes, reap child and propagate exit status.

### Consent and custody

Use the existing effect gate, [disclosure](../../crates/engine/src/execution/disclosure.rs), [scrubber](../../crates/engine/src/execution/scrub.rs) and [vault](../../crates/engine/src/execution/vault.rs). Before each attempt, including slotted fallback, enforce strictest policy, enrollment, destination, model, exact input digest, operation and revision. Consume Once atomically. Recheck before send and before accepting a delayed response. A changed destination needs its own grant. Stop on revocation, discard late decisions, preserve known charges. Fail-open optimization never approves an effect.

Only approved minimal scrubbed `model` and `prompt` fields may reach a provider. Exclude secret-bearing or uncertain blocks entirely. If safe separation fails, use local rules. Provider credentials go only in authenticated transport to their bound destination. Never export raw spills, private skill banks, unfiltered tool output, local handles, vault contents, login state or grant material through System 1. Scrub errors, logs, cards, fixtures and diagnostics. Respect usage opt-out separately from local accounting.

### Savings and accounting

```rust
pub struct Spend { pub input: Option<u64>, pub output: Option<u64>,
                   pub usd_micros: Option<u64> }
pub struct Savings { pub before: u64, pub after: u64, pub saved: u64 }
pub fn estimate(text: &str) -> u64;
pub fn savings(before: &str, delivered: &str) -> Savings;
pub fn net(delivery: &Savings, attempts: &[Spend]) -> Option<i128>;
```

Use estimator `utf8-v1` (UTF-8 byte count divided by four, rounded up) on both serialized subscription payloads including instructions and handles. Measure only an actual comparable baseline. No credit for hypothetical verbose answers, a bank never offered, unchanged output or an unconfirmed hook delivery. Attribute each transformation once. Store the original and final counts for the logical delivery, with `saved = before.saturating_sub(after)`. Include expansion as overhead when computing signed net `before − after − System 1 input − System 1 output`. For 120 → 40 and 12 decision tokens, show 80 saved and 68 net. Currency remains separate. Unknown usage makes net incomplete. Unknown price never means free.

Extend [quota](../../crates/engine/src/execution/quota.rs) and [usage](../../crates/engine/src/execution/usage.rs) with versioned optional receipts. Common fields are machine, project, account, session, operation, source (managed, hook, proxy), timestamp and revision. One delivery row adds feature breakdown, estimator version and Savings. One attempt row per actual call adds attempt ID, provider, model, outcome, Spend and price snapshot. Persist idempotently with the existing account charge in one journal transaction. Key by machine, account, project, session, logical operation and receipt kind plus attempt ID for attempts. Propagate the same operation through proxy and hook. Source and retries of the same receipt never create a second charge. Count distinct billable fallback attempts even on failure. Reconcile provider turn IDs with ordinary usage before aggregating. No stable identity means no savings claim. Aggregate by time window and source locally without widening disclosure baselines.

### Reuse and consequences

SO remains reference-only for ordered decider clients, residual judgment and eligibility separation. Port only otherskill’s categorized hidden index and relevant-description selection, and tokimi’s deterministic output reduction and optional terse, reuse-first instructions. Verify MIT rights at each selected upstream revision before copying or adapting material. No runtime invocation, installation or import of those tools.

For each actual port record source paths and adaptations beside the implementation, preserve copyright and full MIT text under `notices/`, and add a `[[dependency]]` with name, origin, exact revision, license and repository-relative notice in [parity/reuse.toml](../../parity/reuse.toml). Record each synthetic or scrubbed comparison file as `[[fixture]]` with parity-relative path, origin, revision, SHA-256, license and capture kind per [parity guidance](../../parity/README.md). Verify pins manually for new origins. [xtask reuse](../../crates/xtask/src/reuse.rs) checks for nonempty origins and revisions, allowed licenses, notice existence and fixture integrity. Run `cargo --locked xtask reuse`. This design imports no upstream material.

### Production wiring

Engine builds the provider chain from `system1-providers.json` in the data folder, version 1, at most 16 bindings. Each entry names a target, an HTTPS destination, a model, a vault key reference, a revision, a slot and optional per-call and per-million price snapshots. A missing, oversize or malformed file means no chain and deterministic local rules. A private root certificate for gateways may sit beside it as `system1-providers-ca.pem`. Transport is HTTPS only, never follows redirects, bounds the body at the output limit and shapes the request and reply for OpenRouter and Cloudflare chat, Cloudflare native and Google `generateContent` destinations. Secrets come from the device vault, which prefers the system keyring and falls back to owner-only files under the data folder where no keyring exists.

Hooks, managed launches and the proxy call the chain only for optional narrowing and extraction inside a bounded deadline, and fail soft to the deterministic result on any error. Account selection, ranking and relevance remain local and free. `decide_route_with` applies the tier plan to routing decisions. The proxy ranks tools by overlap between name, description and the session's tool-call text. The service recomputes proxy savings from the original page and policy rather than trusting a client claim, compacts requested `tools/call` text results with a spill and re-query, and sweeps expired spills periodically. A model-facing re-query returns diagnostic lines only, scrubbed, with stable offsets.

Unsupported hooks can reduce coverage. Keep the original turn usable, display actual coverage and test the [pending cases](../edge-cases/README.md) before claiming savings.
