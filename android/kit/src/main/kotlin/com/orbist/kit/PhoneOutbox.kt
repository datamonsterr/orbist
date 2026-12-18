package com.orbist.kit

import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineDispatcher
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import java.util.UUID

/**
 * Scope for cached conversation rounds and queued asks.
 * [All] (absent aggregate scope) and [Global] ("global") are kept strictly distinct.
 */
@Serializable
sealed interface OutboxScope {
    @Serializable
    @SerialName("all")
    data object All : OutboxScope

    @Serializable
    @SerialName("global")
    data object Global : OutboxScope

    @Serializable
    @SerialName("project")
    data class Project(val projectId: String) : OutboxScope {
        init {
            require(projectId.isNotBlank() && projectId != "global" && projectId.length <= PhoneOutbox.MAX_PROJECT_ID_LENGTH) {
                "Invalid project scope"
            }
        }
    }

    fun storageKey(): String = when (this) {
        All -> "all"
        Global -> "global"
        is Project -> "project:$projectId"
    }

    companion object {
        fun fromProjectId(projectId: String?): OutboxScope = when (projectId) {
            null -> All
            "global" -> Global
            else -> Project(projectId)
        }
    }
}

@Serializable
data class OutboxProject(
    val id: String,
    val key: String,
    val name: String,
)

@Serializable
enum class OutboxRefusalReason {
    @SerialName("expired") Expired,
    @SerialName("revoked") Revoked,
    @SerialName("home_changed") HomeChanged,
    @SerialName("superseded") Superseded,
    @SerialName("invalid") Invalid,
    @SerialName("project_missing") ProjectMissing,
    @SerialName("rejected") Rejected,
}

@Serializable
sealed interface OutboxEntryStatus {
    @Serializable
    @SerialName("queued")
    data object Queued : OutboxEntryStatus

    @Serializable
    @SerialName("uncertain")
    data object Uncertain : OutboxEntryStatus

    @Serializable
    @SerialName("refused")
    data class Refused(val reason: OutboxRefusalReason) : OutboxEntryStatus
}

@Serializable
data class OutboxEntry(
    val id: String,
    val text: String,
    val scope: OutboxScope,
    val createdAtMs: Long,
    val status: OutboxEntryStatus,
)

/**
 * Text-only cached conversation round: no attachments, cards HTML, credentials, tools, withdrawn text, or blobs.
 */
@Serializable
data class CachedConversationRound(
    val id: String,
    val atMs: Long,
    val userText: String,
    val replyText: String? = null,
)

@Serializable
data class TrustRow(val id: String, val name: String, val device: String? = null, val role: String? = null)

@Serializable
data class DeviceTrust(val revision: Long, val devices: List<TrustRow>, val challenges: List<TrustRow>)

@Serializable
data class LostDevice(val device: String, val key: String, val revision: Long, val notify: Boolean)

@Serializable
data class OutboxSnapshot(
    val trust: DeviceTrust? = null,
    val lost: LostDevice? = null,
    val version: Int = 1,
    val hostPin: String,
    val phonePin: String,
    val pairingId: String? = null,
    val offlineQueueAllowed: Boolean = false,
    val lastContactAtMs: Long? = null,
    val projects: List<OutboxProject> = emptyList(),
    val identityBlocked: Boolean = false,
    val pending: List<OutboxEntry> = emptyList(),
    val cachedRounds: Map<String, List<CachedConversationRound>> = emptyMap(),
)

/** Freshly verified session authority supplied by D2 on live connection; never inferred from disk. */
data class VerifiedAuthority(
    val hostPin: String,
    val phonePin: String,
    val pairingId: String,
    val fullAccess: Boolean,
    val capabilities: Set<String>,
    val projects: List<OutboxProject>,
    val contactAtMs: Long,
) {
    val supportsKeyedAsks: Boolean
        get() = fullAccess &&
            pairingId.isNotBlank() &&
            pairingId.length <= PhoneOutbox.MAX_PAIRING_ID_LENGTH &&
            capabilities.contains(PhoneOutbox.CAPABILITY_WORKSPACE) &&
            capabilities.contains(PhoneOutbox.CAPABILITY_KEYED_ASKS)
}

sealed interface OutboxReadResult {
    data object Missing : OutboxReadResult
    data class Loaded(val snapshot: OutboxSnapshot) : OutboxReadResult
    data class LockedOrCorrupt(val reason: String) : OutboxReadResult
}

interface OutboxStorage {
    suspend fun read(hostPin: String, phonePin: String): OutboxReadResult
    suspend fun write(hostPin: String, phonePin: String, snapshot: OutboxSnapshot)
    suspend fun delete(hostPin: String, phonePin: String)
}

data class OutboxState(
    val hostPin: String,
    val phonePin: String,
    val pairingId: String?,
    val offlineQueueAllowed: Boolean,
    val identityBlocked: Boolean,
    val lockedOrCorrupt: Boolean,
    val lastContactAtMs: Long?,
    val projects: List<OutboxProject>,
    val pending: List<OutboxEntry>,
    val activeDispatchId: String?,
    val trust: DeviceTrust? = null,
    val lost: LostDevice? = null,
) {
    val pendingActionCount: Int
        get() = pending.count { it.status == OutboxEntryStatus.Queued || it.status == OutboxEntryStatus.Uncertain }

    fun pendingFor(scope: OutboxScope): List<OutboxEntry> = when (scope) {
        OutboxScope.All -> pending
        is OutboxScope.Global, is OutboxScope.Project -> pending.filter { it.scope == scope }
    }

    fun pendingCountFor(scope: OutboxScope): Int =
        pendingFor(scope).count { it.status == OutboxEntryStatus.Queued || it.status == OutboxEntryStatus.Uncertain }
}

enum class EnqueueRejectReason {
    BlankText,
    TextTooLarge,
    InvalidScope,
    ProjectNotFound,
    UnsupportedOrReadOnly,
    IdentityBlocked,
    LockedOrCorrupt,
    QueueFull,
}

sealed interface EnqueueResult {
    data class Queued(val entry: OutboxEntry) : EnqueueResult
    data class Rejected(val reason: EnqueueRejectReason) : EnqueueResult
    data class StorageError(val message: String) : EnqueueResult
}

data class OutboxDispatch(
    val entry: OutboxEntry,
    val token: String,
)

sealed interface BeginSendResult {
    data class Ready(val dispatch: OutboxDispatch) : BeginSendResult
    data object None : BeginSendResult
    data class NotAllowed(val reason: String) : BeginSendResult
    data object Busy : BeginSendResult
    data class StorageError(val message: String) : BeginSendResult
}

sealed interface DispatchOutcome {
    data object Confirmed : DispatchOutcome
    data class Refused(val reason: OutboxRefusalReason) : DispatchOutcome
    data object TransportLost : DispatchOutcome
}

sealed interface FinishResult {
    data object Applied : FinishResult
    data object StaleIgnored : FinishResult
    data class StorageError(val message: String) : FinishResult
}

data class RecoveredDraft(
    val text: String,
    val scope: OutboxScope,
)

/**
 * Durable per-(hostPin, phonePin) encrypted outbox and bounded text-only conversation cache.
 * All operations are serialized under a [Mutex] and run storage I/O on [ioDispatcher].
 */
class PhoneOutbox(
    val hostPin: String,
    val phonePin: String,
    private val storage: OutboxStorage,
    private val ioDispatcher: CoroutineDispatcher = Dispatchers.IO,
    private val nowMs: () -> Long = System::currentTimeMillis,
    private val uuidGenerator: () -> String = { UUID.randomUUID().toString() },
) {
    init {
        require(hostPin.isNotBlank() && hostPin.length <= MAX_PIN_LENGTH) { "Invalid hostPin" }
        require(phonePin.isNotBlank() && phonePin.length <= MAX_PIN_LENGTH) { "Invalid phonePin" }
    }

    private data class ActiveDispatch(
        val entryId: String,
        val token: String,
        val generation: Long,
    )

    private val mutex = Mutex()
    private var loaded = false
    private var purged = false
    private var lockedOrCorrupt = false
    private var snapshot = OutboxSnapshot(hostPin = hostPin, phonePin = phonePin)
    private var generation = 0L
    private var activeDispatch: ActiveDispatch? = null

    suspend fun state(): OutboxState = mutex.withLock {
        ensureLoaded()
        snapshot.toState()
    }

    suspend fun pending(): List<OutboxEntry> = mutex.withLock {
        ensureLoaded()
        if (purged || lockedOrCorrupt) emptyList() else snapshot.pending
    }

    suspend fun recordVerifiedSession(authority: VerifiedAuthority): OutboxState = mutex.withLock {
        require(authority.hostPin == hostPin && authority.phonePin == phonePin) { "Authority pin mismatch" }
        ensureLoaded()
        if (purged || lockedOrCorrupt) return@withLock snapshot.toState()

        val pairingMatches = snapshot.pairingId == null || snapshot.pairingId == authority.pairingId
        if (!pairingMatches) {
            return@withLock applyIdentityChangeFence()
        }

        val updatedPending = if (!authority.fullAccess) {
            generation += 1
            activeDispatch = null
            snapshot.pending.map { entry ->
                when (entry.status) {
                    OutboxEntryStatus.Queued, OutboxEntryStatus.Uncertain ->
                        entry.copy(status = OutboxEntryStatus.Refused(OutboxRefusalReason.Revoked))
                    is OutboxEntryStatus.Refused -> entry
                }
            }
        } else {
            snapshot.pending
        }

        val next = snapshot.copy(
            pairingId = authority.pairingId.takeIf { it.isNotBlank() },
            offlineQueueAllowed = authority.supportsKeyedAsks,
            lastContactAtMs = authority.contactAtMs,
            projects = sanitizeProjects(authority.projects),
            identityBlocked = false,
            pending = updatedPending,
        )
        if (commit(next) != null && (!authority.supportsKeyedAsks || !authority.fullAccess)) {
            // Fail closed on auth downgrade even if disk write fails.
            snapshot = next
        }
        snapshot.toState()
    }

    suspend fun updateTrust(trust: DeviceTrust?, pairing: String): Boolean = mutex.withLock {
        ensureLoaded()
        !purged && !lockedOrCorrupt && !snapshot.identityBlocked && snapshot.pairingId == pairing &&
            commit(snapshot.copy(trust = trust)) == null
    }

    suspend fun queueLoss(id: String, notify: Boolean): Boolean = mutex.withLock {
        ensureLoaded()
        val trust = snapshot.trust ?: return@withLock false
        if (purged || lockedOrCorrupt || snapshot.identityBlocked || !snapshot.offlineQueueAllowed ||
            snapshot.lost != null || trust.devices.none { it.id == id }) return@withLock false
        commit(snapshot.copy(lost = LostDevice(id, uuidGenerator(), trust.revision, notify))) == null
    }

    suspend fun deliveredLoss(key: String): Boolean = mutex.withLock {
        ensureLoaded()
        !purged && !lockedOrCorrupt && snapshot.lost?.key == key &&
            commit(snapshot.copy(lost = null, trust = null)) == null
    }

    suspend fun enqueue(text: String, scope: OutboxScope): EnqueueResult = mutex.withLock {
        ensureLoaded()
        if (purged || lockedOrCorrupt) return@withLock EnqueueResult.Rejected(EnqueueRejectReason.LockedOrCorrupt)
        if (snapshot.identityBlocked) return@withLock EnqueueResult.Rejected(EnqueueRejectReason.IdentityBlocked)
        if (!snapshot.offlineQueueAllowed || snapshot.pairingId.isNullOrBlank()) {
            return@withLock EnqueueResult.Rejected(EnqueueRejectReason.UnsupportedOrReadOnly)
        }
        if (scope is OutboxScope.All) {
            return@withLock EnqueueResult.Rejected(EnqueueRejectReason.InvalidScope)
        }
        if (scope is OutboxScope.Project && snapshot.projects.none { it.id == scope.projectId }) {
            return@withLock EnqueueResult.Rejected(EnqueueRejectReason.ProjectNotFound)
        }

        val trimmed = text.trim()
        if (trimmed.isEmpty()) return@withLock EnqueueResult.Rejected(EnqueueRejectReason.BlankText)
        val byteLen = trimmed.toByteArray(Charsets.UTF_8).size
        if (byteLen > MAX_ASK_UTF8_BYTES) return@withLock EnqueueResult.Rejected(EnqueueRejectReason.TextTooLarge)

        val currentBytes = snapshot.pending.sumOf { it.text.toByteArray(Charsets.UTF_8).size }
        if (snapshot.pending.size >= MAX_PENDING_COUNT || currentBytes + byteLen > MAX_PENDING_UTF8_BYTES) {
            return@withLock EnqueueResult.Rejected(EnqueueRejectReason.QueueFull)
        }

        val id = nextUniqueId(snapshot.pending.mapTo(HashSet()) { it.id })
        val entry = OutboxEntry(
            id = id,
            text = trimmed,
            scope = scope,
            createdAtMs = nowMs(),
            status = OutboxEntryStatus.Queued,
        )
        val next = snapshot.copy(pending = snapshot.pending + entry)
        return@withLock when (val err = commit(next)) {
            null -> EnqueueResult.Queued(entry)
            else -> EnqueueResult.StorageError(err)
        }
    }

    suspend fun beginNextSend(authority: VerifiedAuthority): BeginSendResult = mutex.withLock {
        ensureLoaded()
        validateAuthorityForSend(authority)?.let { return@withLock it }
        if (activeDispatch != null) return@withLock BeginSendResult.Busy

        val currentIds = authority.projects.mapTo(HashSet()) { it.id }
        val working = snapshot.pending.toMutableList()
        var dirty = false
        var targetIndex = -1

        for (i in working.indices) {
            val item = working[i]
            if (item.status != OutboxEntryStatus.Queued) continue
            val scope = item.scope
            if (scope is OutboxScope.Project && scope.projectId !in currentIds) {
                working[i] = item.copy(status = OutboxEntryStatus.Refused(OutboxRefusalReason.ProjectMissing))
                dirty = true
                continue
            }
            targetIndex = i
            break
        }

        if (targetIndex == -1) {
            if (dirty) {
                commit(snapshot.copy(pending = working))?.let { return@withLock BeginSendResult.StorageError(it) }
            }
            return@withLock BeginSendResult.None
        }

        val marked = working[targetIndex].copy(status = OutboxEntryStatus.Uncertain)
        working[targetIndex] = marked
        commit(snapshot.copy(pending = working))?.let { return@withLock BeginSendResult.StorageError(it) }

        val token = nextUniqueId(emptySet())
        activeDispatch = ActiveDispatch(marked.id, token, generation)
        BeginSendResult.Ready(OutboxDispatch(marked, token))
    }

    suspend fun beginRetry(entryId: String, authority: VerifiedAuthority): BeginSendResult = mutex.withLock {
        ensureLoaded()
        validateAuthorityForSend(authority)?.let { return@withLock it }
        if (activeDispatch != null) return@withLock BeginSendResult.Busy

        val idx = snapshot.pending.indexOfFirst { it.id == entryId }
        if (idx == -1) return@withLock BeginSendResult.NotAllowed("missing")
        val entry = snapshot.pending[idx]
        if (entry.status != OutboxEntryStatus.Uncertain) {
            return@withLock BeginSendResult.NotAllowed("not_uncertain")
        }

        val scope = entry.scope
        if (scope is OutboxScope.Project && authority.projects.none { it.id == scope.projectId }) {
            val updated = snapshot.pending.toMutableList().apply {
                this[idx] = entry.copy(status = OutboxEntryStatus.Refused(OutboxRefusalReason.ProjectMissing))
            }
            commit(snapshot.copy(pending = updated))?.let { return@withLock BeginSendResult.StorageError(it) }
            return@withLock BeginSendResult.NotAllowed("project_missing")
        }

        commit(snapshot)?.let { return@withLock BeginSendResult.StorageError(it) }
        val token = nextUniqueId(emptySet())
        activeDispatch = ActiveDispatch(entry.id, token, generation)
        BeginSendResult.Ready(OutboxDispatch(entry, token))
    }

    suspend fun finishDispatch(token: String, outcome: DispatchOutcome): FinishResult = mutex.withLock {
        ensureLoaded()
        if (purged) return@withLock FinishResult.StaleIgnored
        val current = activeDispatch
        if (current == null || current.token != token || current.generation != generation) {
            return@withLock FinishResult.StaleIgnored
        }
        activeDispatch = null

        val idx = snapshot.pending.indexOfFirst { it.id == current.entryId }
        if (idx == -1) return@withLock FinishResult.StaleIgnored

        val nextPending = when (outcome) {
            DispatchOutcome.Confirmed -> snapshot.pending.filterNot { it.id == current.entryId }
            is DispatchOutcome.Refused -> snapshot.pending.map {
                if (it.id == current.entryId) it.copy(status = OutboxEntryStatus.Refused(outcome.reason)) else it
            }
            DispatchOutcome.TransportLost -> snapshot.pending
        }

        return@withLock when (val err = commit(snapshot.copy(pending = nextPending))) {
            null -> FinishResult.Applied
            else -> FinishResult.StorageError(err)
        }
    }

    suspend fun copyToDraft(entryId: String): RecoveredDraft? = mutex.withLock {
        ensureLoaded()
        if (purged || lockedOrCorrupt) return@withLock null
        val entry = snapshot.pending.firstOrNull { it.id == entryId } ?: return@withLock null
        if (entry.status !is OutboxEntryStatus.Refused) return@withLock null
        RecoveredDraft(text = entry.text, scope = entry.scope)
    }

    suspend fun discard(entryId: String): Boolean = mutex.withLock {
        ensureLoaded()
        if (purged || lockedOrCorrupt) return@withLock false
        if (snapshot.pending.none { it.id == entryId }) return@withLock false
        if (activeDispatch?.entryId == entryId) {
            activeDispatch = null
            generation += 1
        }
        val next = snapshot.copy(pending = snapshot.pending.filterNot { it.id == entryId })
        commit(next) == null
    }

    suspend fun onIdentityChanged(): OutboxState = mutex.withLock {
        ensureLoaded()
        if (purged || lockedOrCorrupt) {
            generation += 1
            activeDispatch = null
            return@withLock snapshot.toState()
        }
        applyIdentityChangeFence()
    }

    private suspend fun applyIdentityChangeFence(): OutboxState {
        generation += 1
        activeDispatch = null
        val updated = snapshot.pending.map { entry ->
            when (entry.status) {
                OutboxEntryStatus.Queued, OutboxEntryStatus.Uncertain ->
                    entry.copy(status = OutboxEntryStatus.Refused(OutboxRefusalReason.HomeChanged))
                is OutboxEntryStatus.Refused -> entry
            }
        }
        val next = snapshot.copy(
            offlineQueueAllowed = false,
            identityBlocked = true,
            pending = updated,
        )
        if (commit(next) != null) {
            // Fail closed and durably erase any unfenced persisted record so restart cannot forward it.
            deletePersistedRecord()
            lockedOrCorrupt = true
            snapshot = next
        }
        return snapshot.toState()
    }

    suspend fun purge(): OutboxState = mutex.withLock {
        purged = true
        generation += 1
        activeDispatch = null
        snapshot = OutboxSnapshot(hostPin = hostPin, phonePin = phonePin)
        loaded = true
        lockedOrCorrupt = !deletePersistedRecord()
        snapshot.toState()
    }

    suspend fun rePair(authority: VerifiedAuthority): OutboxState = mutex.withLock {
        require(authority.hostPin == hostPin && authority.phonePin == phonePin) { "Authority pin mismatch" }
        generation += 1
        activeDispatch = null
        snapshot = OutboxSnapshot(hostPin = hostPin, phonePin = phonePin)
        loaded = true
        if (!deletePersistedRecord()) {
            purged = true
            lockedOrCorrupt = true
            return@withLock snapshot.toState()
        }
        purged = false
        val fresh = OutboxSnapshot(
            hostPin = hostPin,
            phonePin = phonePin,
            pairingId = authority.pairingId.takeIf { it.isNotBlank() },
            offlineQueueAllowed = authority.supportsKeyedAsks,
            lastContactAtMs = authority.contactAtMs,
            projects = sanitizeProjects(authority.projects),
        )
        lockedOrCorrupt = commit(fresh) != null
        snapshot.toState()
    }

    private suspend fun deletePersistedRecord(): Boolean = try {
        withContext(ioDispatcher) { storage.delete(hostPin, phonePin) }
        true
    } catch (e: CancellationException) {
        throw e
    } catch (_: Exception) {
        false
    }

    suspend fun cacheRounds(
        scope: OutboxScope,
        rounds: List<CachedConversationRound>,
        replace: Boolean = false,
    ): List<CachedConversationRound> = mutex.withLock {
        ensureLoaded()
        if (purged || lockedOrCorrupt || snapshot.identityBlocked || snapshot.pairingId.isNullOrBlank()) {
            return@withLock emptyList()
        }

        val key = scope.storageKey()
        val sanitized = rounds.mapNotNull { round ->
            if (round.id.isBlank() || round.id.length > MAX_ROUND_ID_LENGTH || round.atMs < 0L) return@mapNotNull null
            round.copy(
                userText = truncateSurrogateSafe(round.userText, MAX_ROUND_TEXT_LENGTH),
                replyText = round.replyText?.let { truncateSurrogateSafe(it, MAX_ROUND_TEXT_LENGTH) },
            )
        }

        val merged = LinkedHashMap<String, CachedConversationRound>()
        if (!replace) {
            snapshot.cachedRounds[key].orEmpty().forEach { merged[it.id] = it }
        }
        sanitized.forEach { merged[it.id] = it }

        val bounded = merged.values
            .sortedWith(compareByDescending<CachedConversationRound> { it.atMs }.thenByDescending { it.id })
            .take(MAX_ROUNDS_PER_SCOPE)

        val nextMap = snapshot.cachedRounds.toMutableMap().apply {
            if (bounded.isEmpty()) remove(key) else put(key, bounded)
        }
        val cappedMap = capTotalCachedRounds(nextMap, MAX_TOTAL_CACHED_ROUNDS)
        commit(snapshot.copy(cachedRounds = cappedMap))
        snapshot.cachedRounds[key].orEmpty()
    }

    suspend fun cachedRounds(scope: OutboxScope): List<CachedConversationRound> = mutex.withLock {
        ensureLoaded()
        if (purged || lockedOrCorrupt) return@withLock emptyList()
        snapshot.cachedRounds[scope.storageKey()].orEmpty()
    }

    private suspend fun ensureLoaded() {
        if (loaded) return
        val result = withContext(ioDispatcher) { storage.read(hostPin, phonePin) }
        when (result) {
            OutboxReadResult.Missing -> {
                snapshot = OutboxSnapshot(hostPin = hostPin, phonePin = phonePin)
                lockedOrCorrupt = false
            }
            is OutboxReadResult.Loaded -> {
                if (result.snapshot.hostPin == hostPin && result.snapshot.phonePin == phonePin) {
                    snapshot = result.snapshot
                    lockedOrCorrupt = false
                } else {
                    lockedOrCorrupt = true
                }
            }
            is OutboxReadResult.LockedOrCorrupt -> {
                lockedOrCorrupt = true
            }
        }
        loaded = true
    }

    private suspend fun commit(next: OutboxSnapshot): String? = try {
        withContext(ioDispatcher) { storage.write(hostPin, phonePin, next) }
        snapshot = next
        null
    } catch (e: CancellationException) {
        throw e
    } catch (_: Exception) {
        STORAGE_ERROR_MESSAGE
    }

    private fun validateAuthorityForSend(authority: VerifiedAuthority): BeginSendResult? {
        if (purged) return BeginSendResult.NotAllowed("purged")
        if (lockedOrCorrupt) return BeginSendResult.NotAllowed("locked_or_corrupt")
        if (snapshot.identityBlocked) return BeginSendResult.NotAllowed("identity_blocked")
        if (authority.hostPin != hostPin || authority.phonePin != phonePin) {
            return BeginSendResult.NotAllowed("pin_mismatch")
        }
        if (snapshot.pairingId.isNullOrBlank() || authority.pairingId != snapshot.pairingId) {
            return BeginSendResult.NotAllowed("pairing_mismatch")
        }
        if (!authority.supportsKeyedAsks) {
            return BeginSendResult.NotAllowed("unsupported_or_read_only")
        }
        return null
    }

    private fun nextUniqueId(existing: Set<String>): String {
        repeat(8) {
            val candidate = uuidGenerator()
            if (candidate.isNotBlank() && candidate !in existing) return candidate
        }
        return UUID.randomUUID().toString()
    }

    private fun sanitizeProjects(projects: List<OutboxProject>): List<OutboxProject> {
        val seen = HashSet<String>()
        val out = ArrayList<OutboxProject>(projects.size.coerceAtMost(MAX_PROJECTS))
        for (p in projects) {
            if (p.id.isBlank() || p.name.isBlank()) continue
            if (!seen.add(p.id)) continue
            out.add(
                OutboxProject(
                    id = p.id.take(MAX_PROJECT_ID_LENGTH),
                    key = p.key.take(MAX_PROJECT_KEY_LENGTH),
                    name = p.name.take(MAX_PROJECT_NAME_LENGTH),
                ),
            )
            if (out.size >= MAX_PROJECTS) break
        }
        return out
    }

    private fun truncateSurrogateSafe(value: String, maxChars: Int): String {
        if (value.length <= maxChars) return value
        var end = maxChars
        if (end > 0 && value[end - 1].isHighSurrogate()) {
            end -= 1
        }
        return value.substring(0, end)
    }

    private fun capTotalCachedRounds(
        scopes: Map<String, List<CachedConversationRound>>,
        maxTotal: Int,
    ): Map<String, List<CachedConversationRound>> {
        val total = scopes.values.sumOf { it.size }
        if (total <= maxTotal) return scopes
        val keepers = scopes.entries
            .flatMap { (scopeKey, list) -> list.map { scopeKey to it } }
            .sortedWith(compareByDescending<Pair<String, CachedConversationRound>> { it.second.atMs }.thenByDescending { it.second.id })
            .take(maxTotal)
            .groupBy({ it.first }, { it.second })
        return scopes.keys.mapNotNull { scopeKey ->
            keepers[scopeKey]?.takeIf { it.isNotEmpty() }?.let { scopeKey to it }
        }.toMap()
    }

    private fun OutboxSnapshot.toState() = OutboxState(
        hostPin = hostPin,
        phonePin = phonePin,
        pairingId = pairingId,
        offlineQueueAllowed = offlineQueueAllowed,
        identityBlocked = identityBlocked,
        lockedOrCorrupt = lockedOrCorrupt,
        lastContactAtMs = lastContactAtMs,
        projects = projects,
        pending = pending,
        activeDispatchId = activeDispatch?.entryId,
        trust = trust,
        lost = lost,
    )

    companion object {
        const val CAPABILITY_WORKSPACE = "orbist-workspace-v1"
        const val CAPABILITY_KEYED_ASKS = "orbist-keyed-asks-v1"
        const val MAX_ASK_UTF8_BYTES = 16_384
        const val MAX_PENDING_COUNT = 50
        const val MAX_PENDING_UTF8_BYTES = 256 * 1024
        const val MAX_ROUNDS_PER_SCOPE = 60
        const val MAX_TOTAL_CACHED_ROUNDS = 120
        const val MAX_PROJECTS = 200
        const val MAX_PIN_LENGTH = 256
        const val MAX_PAIRING_ID_LENGTH = 256
        const val MAX_PROJECT_ID_LENGTH = 256
        const val MAX_PROJECT_KEY_LENGTH = 64
        const val MAX_PROJECT_NAME_LENGTH = 256
        const val MAX_ROUND_ID_LENGTH = 256
        const val MAX_ROUND_TEXT_LENGTH = 32_768
        private const val STORAGE_ERROR_MESSAGE = "Outbox storage failed"
    }
}
