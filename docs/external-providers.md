# Recover an external provider

Stop retries on the affected account. Keep the draft and last confirmed checkpoint. Record the host, selected account alias, CLI path and version, time, and error category. Never attach tokens, raw frames, environment dumps or the vault directory to a report.

## Find the credential owner

1. Check the selected computer and login. A host login belongs to that computer's OS user. A managed login uses its own root. Check the identity in the same profile that runs the task. Signing in from an ordinary terminal may update a different profile.
2. On Linux, run the following read-only probes as the desktop or service user in the failing session.

   ```sh
   gdbus call --session --timeout 5 --dest org.freedesktop.secrets \
     --object-path /org/freedesktop/secrets \
     --method org.freedesktop.DBus.Properties.Get org.freedesktop.Secret.Service Collections
   gdbus call --session --timeout 5 --dest org.freedesktop.secrets \
     --object-path /org/freedesktop/secrets/aliases/default \
     --method org.freedesktop.DBus.Properties.Get org.freedesktop.Secret.Collection Locked
   ```

   A missing `gdbus` means the diagnostic tool is absent. A bus connection failure calls for checking the user session. For `ServiceUnknown`, check whether a Secret Service provider such as gnome-keyring is installed and running there. Ask the administrator before changing packages. If the default alias is missing, inspect the intended collection returned above. For `NoReply` or timeout, restore the session service and retry. For `true`, unlock that collection with the desktop password manager.
3. On macOS unlock the login keychain and check the app's access prompt. On Windows check Credential Manager under the account running Orbist. Retry the same operation after access returns. Leave existing records intact.
4. If Orca reports `~/.gemini/antigravity-cli/cache/antigravity-keyring-unavailable`, stop competing agy sessions. The marker may outlive an outage. Restore access first, verify the intended login in the original profile and use the provider's sign-in flow if still ambiguous. Never delete the marker to force a store choice or copy token files between profiles. Orbist managed agy pairs a private `--gemini_dir` with `AGY_CLI_FORCE_FILE_TOKEN_STORAGE=1`.
5. For a sealed-record or spill error, restore the original data path, owner and protected backup as a unit. The record authenticates its scope. Unix stores the sealing key alongside ciphertext, so protect both. Other platforms need the native master key. Never delete `system1-spill-key-v1` to clear an error. Reauthentication cannot recover old encrypted output.

### Which copy will Orbist read?

- A new Linux profile without a session bus or Secret Service can write a sealed value. A timeout, lock or ambiguous backend error holds access. Orbist reconnects on the next native operation. An existing native record stays native through outages.
- A valid sealed record remains authoritative when the service returns. Explicitly storing a replacement commits native authority and clears the fallback. Offline removal of a sealed value leaves an authenticated deletion record. A missing or altered sealed record with a sealed marker blocks access.
- For an older plaintext fallback, restore native access first. Matching copies are deduplicated. Confirmed native absence permits migration. If values disagree, preserve both and use a verified fresh sign-in or rotate the affected grant through the original custodian. Keep backups private. Never edit `.source-*`, `.sealed-*` or `.master` manually.
- If an existing spill directory has lost its key, creation is blocked even after the store recovers. Restore the matching backup. Only dependent credential grants wait. An unavailable optional System 1 optimization leaves the original tool result intact.

## Diagnose a run

| Symptom | Action |
| --- | --- |
| Wrong identity or unexpected login prompt | Stop the run. Verify the selected Codex home, Claude configuration, agy directory or Pi agent directory. Remove conflicting shell overrides from the launcher and restart it. Reauthorize only the intended account. |
| Refresh busy or interrupted during a move | Wait for the active turn or refresh to finish. Reconcile the sole holder before retrying. Use the origin for device-bound credentials. If exclusive custody cannot be verified, reauthenticate there. |
| Driver missing after an update | Check the absolute executable and shim target on the execution host. Refresh discovery and the model list. Reselect a removed model explicitly. Review a changed MCP executable again. |
| Rate limit or expired login | Wait for the affected pool's reset or explicitly select an eligible sibling. For expired credentials reauthenticate at the holder. Check the active binding before continuing. |
| Malformed response, stuck steering or unexpected exit | Keep diagnostics on stderr and one complete JSON object per stdout line. Cancel once. Check for surviving provider children on the execution host before resuming from a confirmed checkpoint. Verify any external effect before repeating it. |

## Evidence and limits

Compared Orbist `af73274` against Orca's bundled `orcad-template/orcad-server.js` (SHA-256 prefix `6ce0c8e14a6f0599`), [GOAT 2 a5771310](https://github.com/goat-si/goat/tree/a577131011d3105ca2d8063fe3b2497cd123938b/crates) and [t3code 20a25f27](https://github.com/pingdotgg/t3code/tree/20a25f27097fd328270ea3b7a845a707da7b8166). The following comparisons describe source behavior. [Platform drills](../platform/README.md) need disposable signed-in profiles and unlocked test stores for live evidence.

| Boundary | Reference finding | Orbist protection and test |
| --- | --- | --- |
| Store selection | Orca checks collection lock and timeout separately and blocks ambiguous marker-based switching. GOAT 2 `host-secrets/mcp_oauth_store.rs` checks decryption before mutation. t3code `DesktopConnectionCatalogStore.ts` handles lost OS keys. | Baseline latched failures globally, wrote plaintext and could treat a failed read as absence. Reuse the sealed fallback from `fa08543` and retry native access. [Vault tests](../crates/engine/src/execution/vault/tests.rs) and [locked child](../crates/engine/tests/n03_personal_cloud.rs). |
| Login selection | GOAT 2 `antigravity_auth.rs` distinguishes SystemCli from isolated profiles. t3code `antigravityAuthSupport.ts` documents older CLIs ignoring the ACP storage hint. Orca resolves directory aliases and probes the credential store. | Keep managed roots distinct and exclude automatic host agy sign-in. Verify CLI compatibility with [concurrent launches](../platform/tests/n03_accounts.rs) and [desktop switching](../crates/desktop/tests/live_run.rs). |
| Wrappers and diagnostics | Orca sets `ORCA_SHARED_TOOL_PROCESS_PROVIDER` for shared tools and strips session fields before reuse. GOAT 2 `secret-redaction` masks credentials in arguments. t3code strips conflicting auth overrides before spawning. | Baseline inherited unrelated variables. Scope child environments, keep secret values out of argv and [mask arguments and URL credentials](../crates/engine/src/execution/scrub.rs). Check [launch and discovery](../crates/engine/tests/n03_isolation.rs), [proxy isolation](../crates/headless/tests/proxy_isolation.rs) and [hook delivery](../crates/headless/tests/n03_system1.rs). |
| Refresh | t3code `CodexChatGptSessionLock.ts` serializes profile and token updates across local servers. | Orbist fences idle moves by lease epoch and holds uncertain outcomes across restart. A lease carries no token. [Refresh completion](../crates/sim/tests/n03_personal_cloud.rs) now checks holder, epoch and attempt to reject delayed results even after restart. A lost in-flight attempt needs custody recovery before reuse. [Simulated races](../crates/sim/tests/n03_accounts.rs) and [interrupted custody](../crates/headless/tests/n03_personal_cloud.rs). |
| Discovery | GOAT 2 `version_cache.rs` avoids caching shims. t3code separates model manifests from instance lifecycle. | Orbist probes absolute PATH entries, checks driver availability at launch and holds vanished selections. [Driver confinement](../crates/engine/tests/r01_drivers.rs) and [model refresh](../crates/sim/tests/i03_accounts.rs). |
| Runtime | GOAT 2 owns process groups. t3code `AcpSessionRuntime.ts` escalates shutdown for an unresponsive tree. | Baseline skipped bad JSON, killed only the direct child and matched any “auth” substring. Orbist bounds frames at 4 MiB, rejects malformed messages and stops the native process group on Unix. Windows tree cleanup is best effort while the leader is alive. Independently detached children need host inspection. Check [process tests](../crates/engine/tests/n03_native_runtime.rs), [native turns](../crates/engine/tests/n03_native.rs), [steering](../crates/sim/tests/n03_accounts.rs) and [pool selection after cutoff](../crates/sim/tests/n07_accounts.rs). |
