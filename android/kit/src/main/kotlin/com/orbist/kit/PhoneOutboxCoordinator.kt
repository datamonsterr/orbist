package com.orbist.kit

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.NonCancellable
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonPrimitive
import java.io.IOException

/**
 * Coordinates one `(hostPin, phonePin)` [PhoneOutbox] with its [PhoneSession] lifecycle:
 * - records verified authority only after authenticated welcome AND fresh board (`boardFresh`)
 * - drains queued asks FIFO once on verified reconnect, persisting `Uncertain` before send
 * - handles explicit `Retry` with the exact UUID key and destination
 * - fences on identity/pairing change and purges on revocation/removal
 */
class PhoneOutboxCoordinator(
    val outbox: PhoneOutbox,
    private val scope: CoroutineScope,
    private val nowMs: () -> Long = System::currentTimeMillis,
) {
    private val _state = MutableStateFlow(
        OutboxState(
            hostPin = outbox.hostPin,
            phonePin = outbox.phonePin,
            pairingId = null,
            offlineQueueAllowed = false,
            identityBlocked = false,
            lockedOrCorrupt = false,
            lastContactAtMs = null,
            projects = emptyList(),
            pending = emptyList(),
            activeDispatchId = null,
        ),
    )
    val state: StateFlow<OutboxState> = _state.asStateFlow()

    private val sendMutex = Mutex()
    private val sessionJobs = HashMap<PhoneSession, Job>()

    init {
        scope.launch { refreshState() }
    }

    suspend fun refreshState(): OutboxState {
        val current = outbox.state()
        _state.value = current
        return current
    }

    fun bind(session: PhoneSession) {
        if (session.isSample) return
        if (sessionJobs.containsKey(session)) return

        val previousIdentity = session.onIdentityChanged
        session.onIdentityChanged = {
            previousIdentity?.invoke()
            scope.launch { onIdentityChanged() }
        }

        val job = scope.launch {
            combine(
                session.boardFresh,
                session.orbistPairingId,
                session.homeHasWorkspaceV1,
                session.homeHasKeyedAsksV1,
                session.access,
            ) { boardFresh, pairingId, hasWorkspace, hasKeyedAsks, access ->
                SessionSnapshot(boardFresh, pairingId, hasWorkspace, hasKeyedAsks, access)
            }.collect { snap ->
                if (!snap.boardFresh) return@collect
                val authority = buildAuthority(session, snap)
                val updated = outbox.recordVerifiedSession(authority)
                _state.value = updated
                if (authority.supportsKeyedAsks &&
                    !updated.identityBlocked &&
                    !updated.lockedOrCorrupt &&
                    updated.pending.any { it.status == OutboxEntryStatus.Queued }
                ) {
                    drainOnce(session, authority)
                }
            }
        }
        sessionJobs[session] = job
    }

    suspend fun enqueue(text: String, scope: OutboxScope): EnqueueResult {
        val result = outbox.enqueue(text, scope)
        refreshState()
        return result
    }

    suspend fun retry(entryId: String, session: PhoneSession): BeginSendResult {
        if (!session.boardFresh.value) {
            return BeginSendResult.NotAllowed("not_ready")
        }
        val authority = buildAuthority(
            session,
            SessionSnapshot(
                boardFresh = true,
                pairingId = session.orbistPairingId.value,
                hasWorkspace = session.homeHasWorkspaceV1.value,
                hasKeyedAsks = session.homeHasKeyedAsksV1.value,
                access = session.access.value,
            ),
        )
        return sendMutex.withLock {
            val begin = outbox.beginRetry(entryId, authority)
            refreshState()
            if (begin is BeginSendResult.Ready) {
                deliverAndFinish(session, begin.dispatch)
            }
            begin
        }
    }

    suspend fun discard(entryId: String): Boolean {
        val removed = outbox.discard(entryId)
        refreshState()
        return removed
    }

    suspend fun copyToDraft(entryId: String): RecoveredDraft? = outbox.copyToDraft(entryId)

    suspend fun onIdentityChanged(): OutboxState {
        val updated = outbox.onIdentityChanged()
        _state.value = updated
        return updated
    }

    suspend fun purge(): OutboxState {
        val updated = outbox.purge()
        _state.value = updated
        return updated
    }

    suspend fun rePair(authority: VerifiedAuthority): OutboxState {
        val updated = outbox.rePair(authority)
        _state.value = updated
        return updated
    }

    suspend fun cacheRounds(
        scope: OutboxScope,
        rounds: List<CachedConversationRound>,
        replace: Boolean = false,
    ): List<CachedConversationRound> = outbox.cacheRounds(scope, rounds, replace)

    suspend fun cachedRounds(scope: OutboxScope): List<CachedConversationRound> = outbox.cachedRounds(scope)

    private suspend fun drainOnce(session: PhoneSession, authority: VerifiedAuthority) {
        sendMutex.withLock {
            while (session.boardFresh.value) {
                val begin = outbox.beginNextSend(authority)
                refreshState()
                if (begin !is BeginSendResult.Ready) break
                val outcome = deliverAndFinish(session, begin.dispatch)
                if (outcome is DispatchOutcome.TransportLost) break
            }
        }
    }

    private suspend fun deliverAndFinish(session: PhoneSession, dispatch: OutboxDispatch): DispatchOutcome {
        val outcome = try {
            val payload = PhoneJson.obj(
                "text" to JsonPrimitive(dispatch.entry.text),
                "focusedProjectId" to (dispatch.entry.scope as? OutboxScope.Project)?.projectId?.let(::JsonPrimitive),
                "key" to JsonPrimitive(dispatch.entry.id),
            )
            val result = session.change(PhoneRequest.`converse`, listOf(payload))
            if (result["ok"].flag) {
                DispatchOutcome.Confirmed
            } else {
                DispatchOutcome.Refused(OutboxRefusalReason.Invalid)
            }
        } catch (e: CancellationException) {
            withContext(NonCancellable) {
                outbox.finishDispatch(dispatch.token, DispatchOutcome.TransportLost)
                refreshState()
            }
            throw e
        } catch (_: PhoneError.Unconfirmed) {
            DispatchOutcome.TransportLost
        } catch (_: PhoneError.Unavailable) {
            DispatchOutcome.TransportLost
        } catch (_: IOException) {
            DispatchOutcome.TransportLost
        } catch (_: PhoneError.InvalidReply) {
            DispatchOutcome.Refused(OutboxRefusalReason.Invalid)
        } catch (e: PhoneError.Refused) {
            DispatchOutcome.Refused(classifyRefusal(e.message))
        } catch (_: Exception) {
            DispatchOutcome.TransportLost
        }

        val finishResult = outbox.finishDispatch(dispatch.token, outcome)
        refreshState()
        if (outcome is DispatchOutcome.Confirmed && finishResult is FinishResult.Applied) {
            session.clearConversationCache()
            session.refreshWorkspace()
        }
        return outcome
    }

    private fun buildAuthority(session: PhoneSession, snap: SessionSnapshot): VerifiedAuthority {
        val caps = buildSet {
            if (snap.hasWorkspace) add(PhoneOutbox.CAPABILITY_WORKSPACE)
            if (snap.hasKeyedAsks) add(PhoneOutbox.CAPABILITY_KEYED_ASKS)
        }
        val projects = session.taskBoard.value?.projects?.map {
            OutboxProject(id = it.id, key = it.key ?: "", name = it.name)
        }.orEmpty()
        return VerifiedAuthority(
            hostPin = session.mac.value.pin,
            phonePin = outbox.phonePin,
            pairingId = snap.pairingId.orEmpty(),
            fullAccess = snap.access == "full",
            capabilities = caps,
            projects = projects,
            contactAtMs = session.heardAt.value ?: nowMs(),
        )
    }

    private fun classifyRefusal(message: String?): OutboxRefusalReason {
        val lower = message?.lowercase().orEmpty()
        return when {
            "expired" in lower -> OutboxRefusalReason.Expired
            "superseded" in lower -> OutboxRefusalReason.Superseded
            "project" in lower -> OutboxRefusalReason.ProjectMissing
            "invalid" in lower -> OutboxRefusalReason.Invalid
            "revoked" in lower -> OutboxRefusalReason.Revoked
            else -> OutboxRefusalReason.Rejected
        }
    }

    private data class SessionSnapshot(
        val boardFresh: Boolean,
        val pairingId: String?,
        val hasWorkspace: Boolean,
        val hasKeyedAsks: Boolean,
        val access: String,
    )
}
