# ADR 0010 · Personal cloud, encrypted sync and machine onboarding

Status: proposed, 2026-12-15. [Priority journeys](../journeys.md#personal-cloud-priority) pending.

See [ADR 0011](0011-worker-authority.md), [ADR 0012](0012-host-lifecycle.md) and [ADR 0013](0013-credential-custody.md) for the superseding decisions on folder transfers, power controls and OAuth custody. The proposals below are historical in those areas.

## Context

[N09](../product.md#n09) lets the owner change storage while a workspace runs. [N10](../product.md#n10) lets a new computer discover that workspace before it is trusted. [N11](../product.md#n11) reconstructs an environment on that computer. [N12](../product.md#n12) governs when it can work. A provider receipt, device grant, recovery proof and election vote establish different facts. Keep those decisions separate so losing a service never transfers execution authority.

## Decision and ownership

Add `crates/cloud` (`orbist-cloud`) for provider contracts, route resolution, envelope validation, migration transitions and Managed accounting rules. It takes explicit clocks and effects. No dependency on UI, protocol or engine. These are proposed Rust interfaces. IDs are opaque validated newtypes, revisions and epochs monotonic u64 values, digests fixed-size and opaque bytes bounded on input. Reject unknown schema versions without rewriting saved state.

| Owner | Responsibility |
| --- | --- |
| `domain`, `fleet` | Keep [promotion](../../crates/domain/src/recovery.rs), effect recovery, [consensus](../../crates/fleet/src/consensus.rs), [replication](../../crates/fleet/src/replica.rs), fencing and [checkpoint transfer](../../crates/fleet/src/checkpoint.rs). Adapt metadata-only witness ballots here. |
| `engine` | Implement provider I/O, cryptography, sync, durable operations, isolated setup and maintenance. Reuse [Vault](../../crates/engine/src/execution/vault.rs), [Scrubber](../../crates/engine/src/execution/scrub.rs), [disclosure](../../crates/engine/src/execution/disclosure.rs) and [settings revisions](../../crates/engine/src/execution/settings.rs). |
| `routing`, `policy` | Apply [Admission and ResourceBudget](../../crates/routing/src/lib.rs) before ranking. Intersect profile, assignment, local ceilings and grants before disclosure or change. |
| `protocol`, `headless` | Version [local messages](../../crates/protocol/src/local.rs), authenticate the caller, persist idempotent results in the [service](../../crates/headless/src/service.rs) and enforce [phone host](../../crates/headless/src/phone) permissions. |
| `desktop`, `mobile` | Render [Devices and onboarding](../../design/gpui-redesign/design.md#personal-cloud) from service views. Extend [companion](../../crates/mobile/src/companion.rs) pairing, cached history and outbox. Phones never run tasks. |
| `sim` | Independent journals, fake providers and injectable faults. No cloud credentials, real endpoints or charges in tests. |

### Provider boundary

```rust
pub enum ProviderKind { Local, OrbistManaged, Cloudflare, Docker }
pub enum Capability { Discovery, Sync, History, Backup, Relay, Inbox, Witness, Health, Push }
pub struct Routes {
    pub primary: Destination,
    pub overrides: BTreeMap<Capability, Destination>,
}
pub struct Destination { pub kind: ProviderKind, pub instance: InstanceId }
pub struct Effective {
    pub destination: Destination, pub inherited: bool, pub scopes: Vec<Scope>,
    pub limits: Vec<Usage>, pub status: Result<(), Reason>,
}
pub fn resolve(routes: &Routes, capability: Capability, offers: &[Offer]) -> Effective;
pub struct Context {
    pub workspace: WorkspaceId, pub operation: OperationId, pub authority: Epoch,
    pub expected: Revision, pub grant: GrantRef, pub deadline: Timestamp,
}
pub struct Copy {
    pub revision: Revision, pub manifest: Digest, pub confirmed_at: Timestamp,
    pub destination: Destination,
}
pub enum Reason { Offline, Denied, MissingScope(Scope), Paid, Unsupported,
    Full(Resource), Stale, Conflict, Locked, Corrupt, Unavailable, Incompatible }
pub trait Provider: Send + Sync {
    fn kind(&self) -> ProviderKind;
    fn inspect(&self, ctx: &Context) -> Result<Vec<Offer>, Reason>;
    fn provision(&self, ctx: &Context, plan: &ApprovedPlan) -> Result<InstanceId, Reason>;
    fn head(&self, ctx: &Context) -> Result<Option<Copy>, Reason>;
    fn put(&self, ctx: &Context, chunk: &SealedChunk) -> Result<Digest, Reason>;
    fn get(&self, ctx: &Context, digest: Digest) -> Result<SealedChunk, Reason>;
    fn publish(&self, ctx: &Context, manifest: &SealedManifest) -> Result<Copy, Reason>;
    fn transition(&self, ctx: &Context, step: &Transition) -> Result<Receipt, Reason>;
    fn receipt(&self, ctx: &Context) -> Result<Option<Receipt>, Reason>;
    fn prune(&self, ctx: &Context, plan: &ApprovedPrune) -> Result<Usage, Reason>;
}
pub struct Usage {
    pub resource: Resource, pub used: u64, pub limit: Option<u64>,
    pub reset_at: Option<Timestamp>,
}
pub struct Offer {
    pub capability: Capability, pub scopes: Vec<Scope>, pub limits: Vec<Usage>,
    pub status: Result<(), Reason>,
}
pub struct Local(Store);
pub struct OrbistManaged(ManagedClient);
pub struct Cloudflare(CloudflareClient);
pub struct Docker(DockerClient);
pub struct FakeProvider(FakeStore);
impl Local { pub fn open(root: &Path) -> Result<Self, Reason>; }
impl OrbistManaged { pub fn new(account: Subject, session: VaultRef) -> Self; }
impl Cloudflare { pub fn new(account: AccountId, token: VaultRef) -> Self; }
impl Docker { pub fn new(endpoint: Endpoint, volume: VolumeId, auth: VaultRef) -> Self; }
impl FakeProvider {
    pub fn new(kind: ProviderKind, store: FakeStore) -> Self;
    pub fn fail_next(&mut self, boundary: Boundary, reason: Reason);
}
pub enum Transition { Freeze, Fence, Activate(FenceProof), Resume(AbortProof) }
pub trait Witness {
    fn vote(&self, request: &SignedBallot) -> Result<SignedVote, Reason>;
}
```

The four engine adapters and the simulator fake implement `Provider` from `cloud`. Engine constructs `Box<dyn Provider>` per configured instance on an I/O worker. Local embeds a durable store without sign-in. The other adapters use scoped vault references. The engine resolves vault handles locally. Keep provider credentials out of serialized contexts. An offer describes one capability's scopes, usage and availability. Missing or denied capabilities stay visibly unavailable. Use a separate scoped handle per optional service, especially `Witness`. Never expose a storage handle to a voter. Validate the caller against current membership on every operation. Atomically bind each mutation receipt to workspace, operation ID, epoch and input digest. Identical retries return the original result, changed inputs conflict. Compare expected revision on publication and transitions. Read back uncertain outcomes before retrying.

Settings → Devices → Personal cloud shows one primary per workspace, Local by default, and last confirmed sync. Collect only missing configuration. Show changed destinations and categories before enabling. Advanced overrides start collapsed. Reset removes one exception. A relay override changes no storage or vote. Route new history independently and keep earlier manifests addressable. Changing an override never silently moves old history. No dashboard or rented compute. Execution stays on enrolled computers including SSH/VPS hosts.

- Local pairs directly even with Orbist unreachable. No remote recovery promise. Prefer authenticated LAN/private paths, optionally system or built-in Tailscale. On failure use only an authorized end-to-end encrypted relay. Otherwise queue with a reason. Resume direct with the same device, task and attempt IDs.
- Managed reserves per account under one serialized ledger. Target 3 workspaces, 10 distinct computers, 2 distinct phones, 100 MB of encrypted storage and 1,000 accepted webhooks per month. Count device IDs across memberships once. Release the slot after last membership removal. Reserve incremental encrypted bytes before publish, deduplicate retries and release failed reservations. Deduplicate deliveries by origin and ID before quota debit. Return usage, limit, applicable reset and list, cleanup or migration actions before excess pairing or creation. Apply relay fair use only to relay. Preserve local runs, reads, queued changes and existing access. Retry excess after capacity returns. No silent deletion or billing. Projects, local execution and provider accounts have no Managed count cap. Meter shared harness usage and concurrency once per run across workspaces without revealing tasks.
- Open-source Cloudflare and Docker deployments operate independently of Orbist. Check scopes and free availability first. Reconcile named resources against recorded IDs on retry. Provision Workers and D1 automatically. Bind SQLite-backed Durable Objects and R2 only when selected and available without paid activation. Docker runs one lightweight container using SQLite on a named persistent volume. Verify volume identity on recreate. Default to compatible automatic service upgrades unless pinned. Quiesce writes, verify a restorable backup, upgrade, probe schema and read/write health, then reopen. On interruption restore both previous version and data before serving. Confirm breaking changes separately from app preferences.
- Shared Orbist services are optional SSO and discovery, encrypted relay and official push. Authenticate incoming webhooks at the chosen inbox, seal payloads for the workspace and acknowledge only durable insertion. On return journal outcome and delivery key together. Reconcile uncertain effects before replay.

### Provider adapters and live verification

Every provider implements the same `Provider` trait: `inspect`, `head`, `put`, `get`, `publish`, `transition`, `receipt` and `prune`, each taking a `Context`. `Local` wraps the embedded store. `OrbistManaged`, the Cloudflare Worker and the Docker container speak one HTTP protocol, so the client is shared:

| Call | Request |
| --- | --- |
| offers | `GET /v1/offers` |
| head | `GET /v1/workspaces/{workspace}/head` |
| chunk | `PUT` or `GET /v1/workspaces/{workspace}/chunks/{hex}` |
| publish | `POST /v1/workspaces/{workspace}/publish` with `{revision, chunks, sealed}` |
| transition | `POST /v1/workspaces/{workspace}/transition` with `{step, proof}` |
| receipt | `GET /v1/workspaces/{workspace}/receipts/{operation}` |
| prune | `POST /v1/workspaces/{workspace}/prune` with `{keep, consent}` |

The context travels in `x-orbist-operation`, `x-orbist-epoch`, `x-orbist-expected`, `x-orbist-grant` and `x-orbist-deadline`. Only `https://` and loopback `http://` endpoints are accepted.

Cloudflare provisioning uses the REST API with an account ID and API token read from the vault, never from code: a D1 database, an optional R2 bucket, the Worker script with its bindings and the `workers.dev` subdomain. R2 error 10042 is reported as a paid-plan requirement. Docker provisioning uses the Engine API on the local Unix socket: a named volume labeled with the instance, one container with SQLite on that volume and an image pull on first use. The Managed client enforces storage limits before it sends a write. GitHub and Google sign-in use the authorization-code flow with PKCE over the workspace HTTP stack (`ureq`); no new HTTP or OAuth crate was added.

Automated tests use local mock HTTP, HTTPS and Unix-socket servers and assert exact requests. Live checks are skipped unless explicitly enabled:

| Variable | Meaning |
| --- | --- |
| `ORBIST_LIVE_CLOUD` | Directory of vault files `cloudflare-account` and `cloudflare-token`, enables the Cloudflare and Google checks in `crates/cloud/tests/live_adapters.rs` |
| `ORBIST_LIVE_DOCKER_SOCKET` | Path of a Docker Engine socket, enables the Docker ping check |

The Docker adapter needs an image that serves the wire protocol on port 8787 with a `/data` volume. Publishing that image is not automated here.

Managed limits are counted in the account ledger. Pairing a computer or phone reserves a slot before the device is admitted, removal releases it, and publishing reserves the copy size before any byte is sent and settles it afterwards. Local primaries leave the ledger untouched.

### Moving the primary

```rust
pub struct MovePlan {
    pub id: MoveId, pub from: Routes, pub to: Routes, pub base: Revision,
    pub epoch: Epoch, pub consent: ConsentRef,
}
pub enum Phase { Preflight, Copying, Paused, Verified, Fenced, Active, Retained, Cleaned }
pub fn advance(plan: &MovePlan, phase: Phase, evidence: &MoveEvidence) -> Result<Phase, Reason>;
```

Persist plan, phase, per-step operation IDs and receipts in the workspace journal. Serialize moves and pin consent to effective route changes. Recheck capacity, permissions, retention, optional capabilities and destination identity before sending bytes. Copy sealed manifests and chunks to an inactive namespace while writes continue. Verify authenticated content and counts. Pause publication and inbox consumption, buffer new work durably, drain in-flight writes and catch up through the last acknowledged revision including grants, receipts, tombstones, pending outcomes and inbox cursors. Preserve workspace, device, task and event IDs.

Verify the final manifest against the frozen source. Fence the source durably before activating the target at the next provider epoch. Bind proof to move, source, destination, digest and epoch. Reject old writers even after restart. Publish new routes and drain buffered work once. Keep provider epochs separate from coordinator terms. Witness replacements require a committed topology change with no overlapping votes.

Before fencing, discard staging and resume the source only after proving activation impossible. On unknown fence or activation results query both receipts and hold writes until decided. After fencing, finish activation from proof. After activation, rollback is a reverse move including every newly acknowledged change. Retain the old source read-only until explicit cleanup consent bound to that inactive instance and move. Never promote on failed integrity or fencing.

### Independent witness

Use `Topology` and `admit_promotion` with verified evidence. Automatic election requires two of three data voters or a majority of two data voters and one independent Cloud witness. With witness disconnected both data votes are required. Two data machines alone without a configured third voter retain manual recovery or handoff. Workers do not enlarge quorum. Persist only workspace/topology identity, promised term, candidate and committed watermark at the witness. Authenticate the topology and candidate, persist before responding and return one idempotent vote per term. Never send append entries, checkpoint data or task keys. Reject competing ballots, stale generations and witness candidacy. A witness cannot lead, execute, store replicas or satisfy a copy acknowledgment. Fence the prior coordinator and require a data standby current through acknowledged tasks, requests and approvals before dispatch or commit. Cloud backup is outside quorum.

### Identity, custody and sync

```rust
pub enum Issuer { GitHub, Google }
pub struct Subject { pub issuer: Issuer, pub subject: String }
pub enum Proof { Device(ApprovalRef), AccountKit(VaultRef), WorkspaceKit(VaultRef) }
pub struct SyncPolicy {
    pub excluded: BTreeSet<Category>, pub retention: Retention,
    pub eligible_secrets: Option<ConsentRef>, pub edits: Option<ConsentRef>,
}
pub struct SyncState {
    pub destination: Destination, pub categories: Vec<Category>, pub last: Option<Copy>,
    pub pending: u64, pub stalled: Option<Reason>, pub retry_at: Option<Timestamp>,
}
pub fn preview_restore(ctx: &Context, copy: &Copy, proof: Proof) -> Result<Preview, Reason>;
pub fn confirm_restore(ctx: &Context, preview: PreviewId, consent: ConsentRef) -> Result<Revision, Reason>;
```

Explain discovery, sync and recovery at launch. Offer GitHub, Google or Skip. Orbist releases embed registered native OAuth clients with PKCE and loopback redirects. The embedded secrets are extractable and cannot be treated as confidential. A runtime client ID instead uses only the device-vault secret, with no built-in fallback. An issuer without a pair shows unavailable with the reason and a [Setup steps](../development.md#sign-in-setup) link, and Skip always works. Persist Skip and prompt again only for a requested capability requiring login. Verify issuer, audience, nonce, expiry and subject. Never merge by email. Sign-in discovers opaque locked workspaces only. It grants no trust, keys, harness or integration access. Pair with an expiring single-use challenge bound to workspace, public device key, role and intended target. Check matching phrase or phone QR and explicit confirmation. A trusted computer or explicitly enabled phone may approve the new identity within its grants. Reject swapped, expired, revoked or replayed proofs.

Generate independent random workspace keys. Keep device private keys and unwrapped secrets in local vault custody. Wrap workspace keys separately to authorized device keys and, by default, the account recovery public key. The owner holds the corresponding private recovery material offline in the account kit. It recovers all default workspaces after total device loss. Isolated workspaces use their own kit instead. Verify possession before changing policy, rotate on isolation and retire earlier account wrappers. Previously decrypted history cannot be recalled. Providers receive ciphertext, public wrappers and minimum routing, size and version metadata. Separate workspace membership, grants, keys, memory, histories and search even for identically named projects.

Seal allowlisted projections before any transport. Use authenticated encryption with a fresh unique nonce per key and message, binding schema, workspace, category, key epoch, revision and chunk identity. Authenticate signed manifests and parent revisions, bound lengths, reject substitution and rollback against the durable high-water mark. Reuse audited crypto through a reviewed adapter. Use the locked RustCrypto [chacha20poly1305 0.10.1](https://docs.rs/chacha20poly1305/0.10.1/chacha20poly1305/) XChaCha20-Poly1305 adapter. [Context7’s RustCrypto AEAD examples](https://context7.com/rustcrypto/aeads) confirm the 24-byte nonce and authenticated header interface. Each snapshot is one authenticated chunk with categories inside the encrypted body. Generate a random nonce per write. Sign the version, bounded header, recipient wrappers and ciphertext with a separately pinned Ed25519 key (ed25519-dalek 3). Wrap the random workspace key to each recipient with [crypto_box 0.9.1 sealed boxes](https://docs.rs/crypto_box/0.9.1/crypto_box/struct.PublicKey.html#method.seal). Rebuild wrappers on every new copy and rotate the data key on isolation or removal. Keep the account or workspace recovery private key offline. These dependencies are already locked and use licenses permitted by deny.toml. Its existing curve25519-dalek exception covers crypto_box on stable. Review platform vault custody and signer pin distribution before deployment.

Derive the local state key with HKDF-SHA-256 from a separate random key held in custody, never from the signing key. Migrate state sealed under the earlier signer-derived key once, then retire that key. Hand the Ed25519 signing key only to authorized writer devices as a recipient-wrapped grant. Read-only holders keep the content key without it and cannot produce an accepted snapshot. Record every published copy in the durable high-water mark and check it again before preview and confirmation of a restore, so a replayed older signed copy is refused. Bind provider write receipts to workspace, operation, epoch and input digest, and advance the source epoch when fencing.

- Automatically sync authorized preferences, tools, instructions, skills, MCP configuration, account references, projects, policies, history, checkpoints and usage. Apply per-category exclusions, destination consent and scrub before staging and again on retry. Never sync cookies, machine capacity limits, caches, build outputs, private device keys or raw credentials in configuration. Eligible vault secrets require a separate recipient-specific opt-in and wrapped transfer. A locked vault holds only dependent work.
- Keep normal granted Git-first and folder snapshot/delta moves and standby copies independent of Cloud backup. Project Cloud checkpoints from scrubbed objective, criteria, progress, results and opaque session/artifact references. Exclude raw edits, patch-bearing tool output and indirect access to deltas by default. Separate workspace and destination opt-in enables sealed uncommitted work backup. Recheck on every upload, stop queued sends on withdrawal and show retention of prior copies. Capture changed evidence at turn boundaries and before sleep without model calls. Measure time to a recoverable copy against ten seconds under healthy links.
- Publish only complete verified manifests. Advance last confirmed copy per destination after durable receipt and integrity verification. Preserve previous revision and time on lock, disconnection, corruption or quota failure. Show pending count, reason, categories, destination and retry. Retry transient failures with bounded backoff or manually using the same ID. Reauthorize changed inputs. Configurable retention protects active restores and the last good copy.
- Merge disjoint field edits against a common base. Preserve conflicting values and deletions for explicit resolution. Hold dependent operations under the intersection of grants. Apply revocations first, rotate affected keys and credentials, then validate identity, authority epoch, grant scope and base revision before replay. Deduplicate by workspace, device and action ID across takeover.
- On iOS and Android keep protected offline history and a durable pending outbox for asks, schedules and decision replies. Surface expired or superseded refusals. While computers sleep, an authorized phone may queue revocation and opt into a generic one-time return alert. Show unavailable paths. Suppress notifications to revoked devices. Privacy disables all Orbist-operated services but allows direct and explicitly approved independent endpoints. Strict offline blocks all network paths including background discovery, providers, push and diagnostics.

Verify applicable proof and decrypt a separate staged copy before preview. Show workspace, source revision and time, destination and local changes at risk. Bind expiring confirmation to proof, target identity, manifest and local revision. Cancellation, changed state, insufficient space or invalid proof leaves local data intact. Recheck access, verify staged data, atomically switch with a durable rollback record and consume confirmation once. Reconcile uncertain effects through `recover_effect`. Show missing evidence rather than promising exact session continuity.

### Environment and account handoff

First Mate delegates to a persistent Environment session with setup skills. Pair after explicit authorization and template and profile selection. Support one-command headless enrollment across networks. Verify target capabilities before placement. The session card tracks pairing, template application, tool installation, target login and verification. Resume by session ID from Devices history.

```rust
pub enum ScanMode { Off, Once, Continuous }
pub enum InventoryChange { Correct(ItemId, SanitizedValue), Forget(ItemId) }
pub fn scan(target: DeviceId, mode: ScanMode, consent: ConsentRef) -> Result<InventoryDelta, Reason>;
pub fn commit_inventory(repo: RepoId, batch: SanitizedBatch, base: CommitId) -> Result<CommitId, Reason>;
pub fn apply_step(session: SessionId, step: StepId, grant: GrantRef) -> Result<StepReceipt, Reason>;
```

On macOS, Linux and Windows require explicit scope before reading variables, dotfiles, packages or resources. Support manual scans and incremental collection. Stop watchers and discard unfinished observations on withdrawal. Inspect, correct or forget machine memory. Sync tombstones and explain retained history. Default to a synced local Git inventory. Optional private GitHub or existing agent-home/repository preserves conventions and unrelated changes. Parse allowed fields, substitute vault references and omit ambiguous content before writing even temporary files, objects, messages or logs. Never import raw history into sync. Batch sanitized changes using an isolated index, check the base before updating the reference and skip empty commits. Push only after separate opt-in for that private destination and review of outgoing history. Stop on unexpected remote, unrelated commits, secrets or divergence.

Resolve template defaults, machine settings and project overrides in increasing specificity within binding policy. Explain source and platform substitutions. Native headless bootstrap requires no model. Install approved missing dependencies inside the isolated workspace. Proceed within grants without blanket approval. Hold only affected steps for system privilege, destruction or new trust. Reconcile interrupted steps by recorded before/after digests. Roll back only owned changes still matching their applied state. Restore repositories, worktrees and checkpoints, verify paths, versions, permissions and a project check before ready. Repair approved safe drift incrementally and surface ambiguity.

Use Personal settings only as authorized, Worker settings within assignment and Restricted explicit narrower grants. Resolve native or external vault references only for the intended child. Delegate minimum scope and duration or execute at the authenticated host. Complete fresh browser/device flow on a trusted screen and verify target and account before binding. Cancel or expire without granting. Keep rotating OAuth refresh custody on one machine. Serialize idle-only transfer, fence the old lease epoch and verify exclusive custody before use. Never clone tokens. On ambiguous transfer hold until reconciled. If unsupported, keep work at holder or authenticate anew.

### Health and maintenance

```rust
pub struct Sample {
    pub device: DeviceId, pub boot: BootId, pub sequence: u64, pub observed: Timestamp,
    pub pressure: Pressure, pub power: Power, pub slots: Slots, pub applied: Revision,
}
pub enum Action { Reclaim(CacheId), LimitConcurrency(u32) }
pub enum Decision { Apply(Action, Explanation), Defer(Explanation) }
pub fn decide(sample: &Sample, policy: &MaintenancePolicy, activity: &Activity, now: Timestamp) -> Decision;
```

Keep bounded per-computer sample and outcome history including last contact, recommendations, override, reason, action, reclaimed bytes and session link. Order by authenticated boot and sequence. Mark disconnected or expired readings stale by local receipt time. A cached provider response cannot refresh contact. Require a fresh host check for consequential actions. Derive effective admission from slots, physical headroom, battery, thermal pressure, reservations and user ceilings. Explain reductions, respect overrides within safety limits, defer maintenance under load and never terminate existing work.

Under [ADR 0012](0012-host-lifecycle.md), Orbist never schedules host sleep or wake. Reject legacy requests and discard queued power actions on upgrade. Reclaim only owned unused rebuildable cache entries after rechecking containment and exclusive lease. Skip symlinks, active builds and unrelated files. Record partial outcomes.

Production inventory and health read the host through `HostSource`: Linux reads the dpkg, apk or rpm database and `/proc`, macOS runs `system_profiler` and `vm_stat`, and Windows queries the uninstall registry keys and PowerShell. Reads happen only inside a consented scan. A consented host package manager runs `apt-get`, `apk`, `dnf`, `brew` or `winget` for approved steps only, refuses names that could be read as options and confirms the installed version afterwards. Readiness compares installed versions with the approved step versions.

Health samples come from the same sources and enter the per-computer history through `Device::receive`. A computer that leaves the fleet is marked with `Device::disconnect`. Cache reclaim removes only directories that carry the ownership and rebuildable markers, sit inside the cache root and are not building or linked.

### Local API

Extend the existing snake_case tagged envelopes with these variants. Wrap each mutation in the service’s keyed request with an operation ID and expected revision. Derive caller and grants from the authenticated connection. Proofs, credentials and destinations cross this API by validated handles. Never serialize recovery material. Views are scoped, scrubbed snapshots. Unsupported peers return a refusal and retain prior settings.

```rust
pub enum LocalRequest {
    CloudStatus(WorkspaceId), PlanCloud(RouteChange), ApplyCloud(ApprovedPlan),
    ResumeMove(MoveId), RollbackMove(MoveId), CleanupSource(ApprovedPrune),
    UpgradeService(UpgradeChoice), SignIn(SignInChoice), ApproveDevice(DeviceApproval),
    RevokeDevice(Revocation), SetSync(PolicyChange), RetrySync(Retry),
    ResolveSync(Resolution), PreviewRestore(RestoreRequest), ConfirmRestore(Confirmation),
    ScanMachine(ScanRequest), EditInventory(InventoryEdit), ConfigureInventory(RepoChoice),
    StartSetup(SetupRequest), ResumeSetup(SessionId), RollbackSetup(SessionId),
    DeviceHealth(DeviceId), DeviceHistory(HistoryQuery),
    Maintain(MaintenanceRequest), QueueMobile(MobileAction),
}
pub enum LocalReply {
    Cloud(CloudView), CloudPlan(MovePlan), Migration(MoveStatus), Identity(IdentityView),
    Sync(SyncState), RecoveryPreview(Preview), Restored(Revision), Inventory(InventoryView),
    Setup(SessionView), Health(HealthView), History(HistoryPage), Maintenance(Decision),
    Pending(OperationId), Done, Refused { reason: String },
}
```

Status and history reads never mutate. Plan before changing destinations, then submit the consented plan. Long operations return Pending and expose durable progress in the corresponding view. SignIn includes Skip. Existing pairing, ask and answer handlers still enforce their own roles. Translate typed failure reasons into actionable refusals without leaking another workspace.

### External boundaries and consequences

| Deployment dependency | Deterministic substitute |
| --- | --- |
| Managed endpoints, authorization, Cloudflare provisioning and Docker engine | Same provider suite over four configured fakes with persistent temporary stores, recorded scope and plan responses, atomic ledger, lost replies, restart and corrupted chunks |
| Identity issuers, platform vault, external secret manager, trusted screen and rotating provider | Scripted issuer subjects and expiring challenges, isolated memory vaults and single-holder lease recorder. Exercise actual envelope verification with synthetic keys |
| Peer discovery, relay, push, webhook ingress and independent witness | Partitionable links with byte recorder, durable fake inbox, alert sink and separate metadata-only voter |
| Native inventory, Git hosting, installers, host metrics | Temporary local repositories, fake remote, fixture filesystem and OS adapters with controllable activity, clock and leases |

Run the same assertions after every durable boundary. Real deployment still needs scoped service setup, platform key custody and provider compatibility checks. Keep these outside automated tests. Context7 references checked for [Workers bindings](https://developers.cloudflare.com/workers/wrangler/configuration/), [D1 creation](https://developers.cloudflare.com/api/resources/d1/subresources/database/methods/create/), [R2 bindings](https://developers.cloudflare.com/r2/api/workers/workers-api-usage/), [Docker volumes](https://docs.docker.com/engine/storage/volumes/), [SQLite transactions](https://www.sqlite.org/lang_transaction.html) and [Git alternate index](https://git-scm.com/docs/git).

A single hosted authority would simplify enrollment but break independent operation. Giving the witness an ordinary replica interface risks exposing task bytes. Separate capabilities cost additional receipts, retained storage and blocked writes during an uncertain cutover. They preserve one writer and allow recovery without handing a service decryption keys.

### Production provisioning and sealed Store contract (#137)

Place owner-only files (0600, directory 0700) under the service directory in
`personal-cloud/{managed,cloudflare,docker}/`. Each configured provider has
`instance` (stable positive decimal ID), `token` (independent random service bearer,
or approved Managed session), and `store-key` (32 random bytes as 64 hex digits,
kept off the server). Restart after changing configuration. Keep the key and
instance stable across upgrades and recovery. A `personal-cloud/strict-offline`
file blocks provider requests, including provisioning and upgrade commands.
No credentials are accepted through desktop requests.

* Managed needs `endpoint`, an HTTPS origin (HTTP only on loopback for tests).
  Missing configuration leaves Managed unavailable. An operator must issue the
  session for an approved account and device. The backend must authenticate,
  authorize workspace membership, enforce quota before committing and isolate
  workspaces by account.
* Cloudflare needs `account`, `api-token` scoped to Workers Scripts Edit and D1
  Edit, and `scopes` containing the JSON array `["Worker","D1"]`. For SQLite
  Durable Objects add `"SqliteObject"` and create `sqlite-object`. For an already
  enabled bucket service add R2 Edit, `"R2"` and `r2`. No billing API is called.
  [Worker upload](https://developers.cloudflare.com/api/resources/workers/subresources/scripts/methods/update/),
  [script migration tags](https://developers.cloudflare.com/api/resources/workers/subresources/scripts/methods/list/),
  [SQLite classes](https://developers.cloudflare.com/durable-objects/reference/durable-objects-migrations/)
  and [D1 creation](https://developers.cloudflare.com/api/resources/d1/subresources/database/methods/create/)
  define the provisioning requests. Keep the selected storage mode stable. The private deployment receipt prevents startup from redeploying a pinned Worker.
* Docker needs `endpoint` (absolute Engine Unix socket path) and `port` (free
  loopback port). Build with `docker build -t orbist-store:1 crates/cloud/docker`.
  The service checks ownership of volume orbist-data-ID on recreation.

The migration and sync transaction boundary is one opaque Store record. In
addition to the per-chunk API above, use `/v1/workspaces/{decimal-id}/store`
with Bearer auth. GET returns 204 for absent, otherwise 200 with big-endian
u64 version followed by opaque bytes. PUT sends expected decimal version in
`x-orbist-version` (zero for create), then a 24-byte random nonce and
XChaCha20-Poly1305 ciphertext of Store JSON with the next big-endian version as
associated data. Atomically compare, increment and replace. Return 204 only
after durable commit, 409 on conflict. Re-read before retrying. Enforce backend
record size limits and refuse oversized writes without changing prior data.
CAS assumes a non-equivocating backend. It does not replace an independent
witness for promotion.

Self-hosters may install a trusted local executable named `upgrade` in their
private provider directory. A `compatible` file requests automatic installation
unless pinned. A `breaking` file containing a positive release ID requires
explicit confirmation. The executable receives only the stage name. Read
credentials from the working directory. `backup` quiesces writers and durably
saves the binary and database, `verify` checks both for restorability, `install`
deploys, `probe` checks schema and read/write health and `reopen` resumes
service and clears the release file. Return zero only on success. Idempotent
`restore` restores both artifacts or cancels an unfinished backup. A durable
`upgrading` marker forces restore, probe and reopen before registration after
a crash. Leave service closed on recovery failure.
