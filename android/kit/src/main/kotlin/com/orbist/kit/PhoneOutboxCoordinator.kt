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
import kotlinx.serialization.json.JsonObject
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

    private data class BoundSession(
        val job: Job,
        val listener: () -> Unit,
        val previousListener: (() -> Unit)?,
        var active: Boolean = true,
    )

    private data class VerifiedConnection(
        val socket: PhoneSocket,
        val authority: VerifiedAuthority,
    )

    private val sendMutex = Mutex()
    private val boundSessions = HashMap<PhoneSession, BoundSession>()
    @Volatile private var purged = false

    init {
        scope.launch { refreshState() }
    }

    suspend fun refreshState(): OutboxState {
        val current = outbox.state()
        _state.value = current
        return current
    }

    fun bind(session: PhoneSession) {
        if (session.isSample || purged) return
        if (boundSessions.containsKey(session)) return

        val previousIdentity = session.onIdentityChanged
        lateinit var bound: BoundSession
        val listener: () -> Unit = {
            previousIdentity?.invoke()
            if (bound.active) {
                scope.launch { onIdentityChanged() }
            }
        }
        session.onIdentityChanged = listener

        val job = scope.launch {
            combine(
                combine(
                    session.boardFresh,
                    session.orbistPairingId,
                    session.homeHasWorkspaceV1,
                    session.homeHasKeyedAsksV1,
                    session.access,
                ) { boardFresh, pairingId, hasWorkspace, hasKeyedAsks, access ->
                    SessionSnapshot(boardFresh, pairingId, hasWorkspace, hasKeyedAsks, access)
                },
                session.taskBoard,
            ) { snap, board ->
                snap to board
            }.collect { (snap, board) ->
                if (!snap.boardFresh) return@collect
                val authority = buildAuthority(session, snap, board)
                val updated = outbox.recordVerifiedSession(authority)
                _state.value = updated
                if (authority.supportsKeyedAsks &&
                    !updated.identityBlocked &&
                    !updated.lockedOrCorrupt &&
                    (updated.lost != null || updated.pending.any { it.status == OutboxEntryStatus.Queued })
                ) {
                    drainOnce(session)
                }
            }
        }
        bound = BoundSession(job = job, listener = listener, previousListener = previousIdentity)
        boundSessions[session] = bound
    }

    fun unbind(session: PhoneSession) {
        val bound = boundSessions.remove(session) ?: return
        bound.active = false
        bound.job.cancel()
        if (session.onIdentityChanged === bound.listener) {
            session.onIdentityChanged = bound.previousListener
        }
    }

    suspend fun enqueue(text: String, scope: OutboxScope): EnqueueResult {
        val result = outbox.enqueue(text, scope)
        refreshState()
        if (result is EnqueueResult.Queued) {
            this.scope.launch { drainBoundSessions() }
        }
        return result
    }

    /**
     * Runs [enqueue] on the coordinator's own [scope] so a UI disposal (sheet close, tab switch, rotation)
     * cannot cancel an in-flight durable write or leave the draft unlocked.
     */
    fun launchEnqueue(
        text: String,
        targetScope: OutboxScope,
        onComplete: suspend (EnqueueResult) -> Unit,
    ): Job = scope.launch {
        val result = enqueue(text, targetScope)
        onComplete(result)
    }

    suspend fun retry(entryId: String, session: PhoneSession): BeginSendResult {
        return sendMutex.withLock {
            val conn = currentVerifiedConnection(session)
                ?: return@withLock BeginSendResult.NotAllowed("not_ready")
            val begin = outbox.beginRetry(entryId, conn.authority)
            if (begin is BeginSendResult.Ready) {
                deliverReadyDispatch(session, begin.dispatch, conn)
            } else {
                refreshState()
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
        purged = true
        for (session in boundSessions.keys.toList()) {
            unbind(session)
        }
        val updated = outbox.purge()
        _state.value = updated
        return updated
    }

    suspend fun rePair(authority: VerifiedAuthority): OutboxState {
        val updated = outbox.rePair(authority)
        purged = updated.lockedOrCorrupt
        _state.value = updated
        return updated
    }

    suspend fun cacheRounds(
        scope: OutboxScope,
        rounds: List<CachedConversationRound>,
        replace: Boolean = false,
    ): List<CachedConversationRound> = if (purged) emptyList() else outbox.cacheRounds(scope, rounds, replace)

    suspend fun cachedRounds(scope: OutboxScope): List<CachedConversationRound> = outbox.cachedRounds(scope)

    val computerReturned = MutableStateFlow(false)

    suspend fun readDevices(session: PhoneSession) {
        val pairing = session.orbistPairingId.value ?: return
        val trust = try {
            PhoneJson.format.decodeFromJsonElement(DeviceTrust.serializer(), session.read("inf:devices:trust"))
        } catch (e: CancellationException) { throw e } catch (_: Exception) { null }
        if (session.orbistPairingId.value == pairing && session.activeVerifiedSocket() != null) {
            outbox.updateTrust(trust, pairing)
            refreshState()
        }
    }

    suspend fun revokeLost(id: String, notify: Boolean): Boolean {
        if (!outbox.queueLoss(id, notify)) return false
        refreshState()
        scope.launch { drainBoundSessions() }
        return true
    }

    suspend fun approveDevice(session: PhoneSession, row: TrustRow) {
        val trust = state.value.trust ?: return
        if (row !in trust.challenges || state.value.pairingId != session.orbistPairingId.value) return
        session.manageDevice(row.device ?: return, row.id, java.util.UUID.randomUUID().toString(), trust.revision)
        readDevices(session)
    }

    private suspend fun drainBoundSessions() {
        for (session in boundSessions.keys.toList()) {
            if (currentVerifiedConnection(session) != null) {
                drainOnce(session)
            }
        }
    }

    private suspend fun drainOnce(session: PhoneSession) {
        sendMutex.withLock {
            while (true) {
                val conn = currentVerifiedConnection(session) ?: break
                val loss = state.value.lost
                if (loss != null) {
                    if (conn.authority.pairingId != state.value.pairingId) break
                    try {
                        session.manageDevice(loss.device, null, loss.key, loss.revision)
                    } catch (e: CancellationException) { throw e } catch (_: Exception) { break }
                    if (session.activeVerifiedSocket() !== conn.socket || !outbox.deliveredLoss(loss.key)) break
                    computerReturned.value = loss.notify
                    refreshState()
                    readDevices(session)
                    continue
                }
                val begin = outbox.beginNextSend(conn.authority)
                if (begin !is BeginSendResult.Ready) {
                    refreshState()
                    break
                }
                val outcome = deliverReadyDispatch(session, begin.dispatch, conn)
                if (outcome is DispatchOutcome.TransportLost) break
            }
        }
    }

    private suspend fun deliverReadyDispatch(
        session: PhoneSession,
        dispatch: OutboxDispatch,
        conn: VerifiedConnection,
    ): DispatchOutcome {
        var outcome: DispatchOutcome = DispatchOutcome.TransportLost
        var finished = false
        try {
            refreshState()
            val payload = PhoneJson.obj(
                "text" to JsonPrimitive(dispatch.entry.text),
                "focusedProjectId" to (dispatch.entry.scope as? OutboxScope.Project)?.projectId?.let(::JsonPrimitive),
                "key" to JsonPrimitive(dispatch.entry.id),
            )
            // Last non-suspending guard before forwarding onto the exact verified socket.
            val currentPairing = session.orbistPairingId.value.orEmpty()
            if (session.mac.value.pin != outbox.hostPin || currentPairing != conn.authority.pairingId) {
                onIdentityChanged()
                finished = true
                return DispatchOutcome.Refused(OutboxRefusalReason.HomeChanged)
            }
            val scope = dispatch.entry.scope
            outcome = if (scope is OutboxScope.Project && session.taskBoard.value?.projects?.none { it.id == scope.projectId } == true) {
                DispatchOutcome.Refused(OutboxRefusalReason.ProjectMissing)
            } else {
                sendForOutcome(session, dispatch, conn, payload)
            }
            val finishResult = withContext(NonCancellable) {
                val result = outbox.finishDispatch(dispatch.token, outcome)
                finished = true
                refreshState()
                result
            }
            if (outcome is DispatchOutcome.Confirmed && finishResult is FinishResult.Applied) {
                if (session.activeVerifiedSocket() === conn.socket) {
                    session.clearConversationCache()
                    session.refreshWorkspace()
                }
            }
            return outcome
        } finally {
            if (!finished) {
                withContext(NonCancellable) {
                    outbox.finishDispatch(dispatch.token, outcome)
                    refreshState()
                }
            }
        }
    }

    private suspend fun sendForOutcome(
        session: PhoneSession,
        dispatch: OutboxDispatch,
        conn: VerifiedConnection,
        payload: JsonObject,
    ): DispatchOutcome = try {
        val result = session.sendGuarded(conn.socket, PhoneRequest.`converse`, listOf(payload)) {
            isLiveAuthorityStillValid(session, dispatch.entry.scope, conn.authority)
        }
        if (result["ok"].flag) {
            DispatchOutcome.Confirmed
        } else {
            DispatchOutcome.Refused(OutboxRefusalReason.Invalid)
        }
    } catch (e: CancellationException) {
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

    private fun currentVerifiedConnection(session: PhoneSession): VerifiedConnection? {
        val socket = session.activeVerifiedSocket() ?: return null
        if (session.mac.value.pin != outbox.hostPin) return null
        val snap = SessionSnapshot(
            boardFresh = session.boardFresh.value,
            pairingId = session.orbistPairingId.value,
            hasWorkspace = session.homeHasWorkspaceV1.value,
            hasKeyedAsks = session.homeHasKeyedAsksV1.value,
            access = session.access.value,
        )
        val authority = buildAuthority(session, snap, session.taskBoard.value)
        if (!authority.supportsKeyedAsks) return null
        return VerifiedConnection(socket, authority)
    }

    private fun isLiveAuthorityStillValid(
        session: PhoneSession,
        scope: OutboxScope,
        expected: VerifiedAuthority,
    ): Boolean {
        if (purged || _state.value.identityBlocked) return false
        if (session.mac.value.pin != outbox.hostPin) return false
        if (session.orbistPairingId.value.orEmpty() != expected.pairingId) return false
        if (session.access.value != "full") return false
        if (!session.homeHasWorkspaceV1.value || !session.homeHasKeyedAsksV1.value) return false
        if (scope is OutboxScope.Project && session.taskBoard.value?.projects?.none { it.id == scope.projectId } == true) {
            return false
        }
        return true
    }

    private fun buildAuthority(session: PhoneSession, snap: SessionSnapshot, board: PhoneBoard?): VerifiedAuthority {
        val caps = buildSet {
            if (snap.hasWorkspace) add(PhoneOutbox.CAPABILITY_WORKSPACE)
            if (snap.hasKeyedAsks) add(PhoneOutbox.CAPABILITY_KEYED_ASKS)
        }
        val projects = board?.projects?.map {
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
