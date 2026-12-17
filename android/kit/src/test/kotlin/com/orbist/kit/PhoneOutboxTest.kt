package com.orbist.kit

import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class PhoneOutboxTest {
    private val hostPin = "host-pin-aaaa"
    private val otherHostPin = "host-pin-bbbb"
    private val phonePin = "phone-pin-1111"
    private val otherPhonePin = "phone-pin-2222"
    private val pairingId = "pairing-opaque-1"
    private val newPairingId = "pairing-opaque-2"
    private val projA = OutboxProject(id = "project/a", key = "A", name = "Alpha")
    private val projB = OutboxProject(id = "project/b", key = "B", name = "Beta")

    private fun authority(
        host: String = hostPin,
        phone: String = phonePin,
        pairing: String = pairingId,
        fullAccess: Boolean = true,
        capabilities: Set<String> = setOf(PhoneOutbox.CAPABILITY_WORKSPACE, PhoneOutbox.CAPABILITY_KEYED_ASKS),
        projects: List<OutboxProject> = listOf(projA, projB),
        contactAtMs: Long = 1_000L,
    ) = VerifiedAuthority(
        hostPin = host,
        phonePin = phone,
        pairingId = pairing,
        fullAccess = fullAccess,
        capabilities = capabilities,
        projects = projects,
        contactAtMs = contactAtMs,
    )

    private class FakeOutboxStorage : OutboxStorage {
        private val data = LinkedHashMap<Pair<String, String>, OutboxSnapshot>()
        var lockedReason: String? = null
        var failWriteMessage: String? = null
        var failDeleteMessage: String? = null
        var writeCount = 0

        override suspend fun read(hostPin: String, phonePin: String): OutboxReadResult {
            lockedReason?.let { return OutboxReadResult.LockedOrCorrupt(it) }
            val snap = data[hostPin to phonePin] ?: return OutboxReadResult.Missing
            return OutboxReadResult.Loaded(snap)
        }

        override suspend fun write(hostPin: String, phonePin: String, snapshot: OutboxSnapshot) {
            failWriteMessage?.let { error(it) }
            writeCount += 1
            data[hostPin to phonePin] = snapshot
        }

        override suspend fun delete(hostPin: String, phonePin: String) {
            failDeleteMessage?.let { error(it) }
            data.remove(hostPin to phonePin)
            lockedReason = null
        }

        fun rawSnapshot(hostPin: String, phonePin: String): OutboxSnapshot? = data[hostPin to phonePin]
    }

    @Test fun lostDeviceWaitsAcrossRestartAndClearsOnlyOnItsReceipt() = runTest {
        val storage = FakeOutboxStorage()
        fun open() = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val box = open()
        box.recordVerifiedSession(authority())
        assertTrue(box.updateTrust(DeviceTrust(9, listOf(TrustRow("7", "Tablet")), emptyList()), pairingId))
        assertTrue(box.queueLoss("7", true))
        val restarted = open()
        val loss = requireNotNull(restarted.state().lost)
        assertTrue(loss.notify)
        assertFalse(restarted.deliveredLoss("other"))
        assertTrue(restarted.deliveredLoss(loss.key))
        assertNull(restarted.state().lost)
    }

    @Test fun enqueueAndRestartPreservesFifoAndScope() = runTest {
        val storage = FakeOutboxStorage()
        var clock = 100L
        var seq = 0
        val outbox1 = PhoneOutbox(
            hostPin, phonePin, storage,
            ioDispatcher = StandardTestDispatcher(testScheduler),
            nowMs = { clock += 10; clock },
            uuidGenerator = { seq += 1; "uuid-$seq" },
        )
        outbox1.recordVerifiedSession(authority())

        val r1 = outbox1.enqueue("  first ask  ", OutboxScope.Project(projA.id))
        val r2 = outbox1.enqueue("second ask", OutboxScope.Global)
        assertTrue(r1 is EnqueueResult.Queued)
        assertTrue(r2 is EnqueueResult.Queued)
        assertEquals("first ask", (r1 as EnqueueResult.Queued).entry.text)
        assertEquals("uuid-1", r1.entry.id)
        assertEquals(OutboxScope.Project(projA.id), r1.entry.scope)
        assertEquals(OutboxScope.Global, (r2 as EnqueueResult.Queued).entry.scope)

        // Restart with a fresh PhoneOutbox instance over the same storage
        val outbox2 = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val restored = outbox2.pending()
        assertEquals(2, restored.size)
        assertEquals("uuid-1", restored[0].id)
        assertEquals("first ask", restored[0].text)
        assertEquals(OutboxEntryStatus.Queued, restored[0].status)
        assertEquals("uuid-2", restored[1].id)
        assertEquals(OutboxScope.Global, restored[1].scope)
        assertTrue(outbox2.state().offlineQueueAllowed)
        assertEquals(pairingId, outbox2.state().pairingId)
    }

    @Test fun writeFailureOnEnqueueLeavesCommittedStateUnchanged() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        outbox.recordVerifiedSession(authority())

        storage.failWriteMessage = "disk full"
        val res = outbox.enqueue("never committed", OutboxScope.Global)
        assertTrue(res is EnqueueResult.StorageError)
        assertTrue(outbox.pending().isEmpty())
        assertNull(storage.rawSnapshot(hostPin, phonePin)?.pending?.firstOrNull())
    }

    @Test fun writeFailureOnBeginNextSendLeavesEntryQueuedAndReturnsNoSend() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val auth = authority()
        outbox.recordVerifiedSession(auth)
        outbox.enqueue("ask one", OutboxScope.Global)

        storage.failWriteMessage = "io failure"
        val begin = outbox.beginNextSend(auth)
        assertTrue(begin is BeginSendResult.StorageError)
        assertEquals(OutboxEntryStatus.Queued, outbox.pending().single().status)
        assertNull(outbox.state().activeDispatchId)
    }

    @Test fun beginNextSendMarksUncertainDurablyBeforeReturningAndOnlyOneActiveDispatch() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val auth = authority()
        outbox.recordVerifiedSession(auth)
        val e1 = (outbox.enqueue("first", OutboxScope.Global) as EnqueueResult.Queued).entry
        val e2 = (outbox.enqueue("second", OutboxScope.Project(projA.id)) as EnqueueResult.Queued).entry

        val begin1 = outbox.beginNextSend(auth)
        assertTrue(begin1 is BeginSendResult.Ready)
        val dispatch1 = (begin1 as BeginSendResult.Ready).dispatch
        assertEquals(e1.id, dispatch1.entry.id)
        assertEquals(OutboxEntryStatus.Uncertain, storage.rawSnapshot(hostPin, phonePin)!!.pending[0].status)

        // Second dispatch blocked while first is active
        assertEquals(BeginSendResult.Busy, outbox.beginNextSend(auth))

        // Confirmed removes only e1, leaving e2 queued
        assertEquals(FinishResult.Applied, outbox.finishDispatch(dispatch1.token, DispatchOutcome.Confirmed))
        val remaining = outbox.pending()
        assertEquals(1, remaining.size)
        assertEquals(e2.id, remaining[0].id)
        assertEquals(OutboxEntryStatus.Queued, remaining[0].status)
    }

    @Test fun uncertainIsNotAutoRetriedAfterRestartAndExplicitRetryReusesExactKeyScopeText() = runTest {
        val storage = FakeOutboxStorage()
        val outbox1 = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val auth = authority()
        outbox1.recordVerifiedSession(auth)
        val e1 = (outbox1.enqueue("check seeds", OutboxScope.Project(projA.id)) as EnqueueResult.Queued).entry
        val e2 = (outbox1.enqueue("second ask", OutboxScope.Global) as EnqueueResult.Queued).entry

        val d1 = (outbox1.beginNextSend(auth) as BeginSendResult.Ready).dispatch
        assertEquals(FinishResult.Applied, outbox1.finishDispatch(d1.token, DispatchOutcome.TransportLost))
        assertEquals(OutboxEntryStatus.Uncertain, outbox1.pending().first().status)

        // Crash / restart
        val outbox2 = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        // beginNextSend skips Uncertain e1 and picks Queued e2
        val d2 = (outbox2.beginNextSend(auth) as BeginSendResult.Ready).dispatch
        assertEquals(e2.id, d2.entry.id)
        assertEquals(FinishResult.Applied, outbox2.finishDispatch(d2.token, DispatchOutcome.Confirmed))

        // Explicit retry of Uncertain e1 preserves exact id (UUID), scope, text
        val retry = outbox2.beginRetry(e1.id, auth)
        assertTrue(retry is BeginSendResult.Ready)
        val rd = (retry as BeginSendResult.Ready).dispatch
        assertEquals(e1.id, rd.entry.id)
        assertEquals(OutboxScope.Project(projA.id), rd.entry.scope)
        assertEquals("check seeds", rd.entry.text)
    }

    @Test fun terminalRefusalStoresSafeCodeAndAllowsOnlyCopyToDraftOrDiscard() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val auth = authority()
        outbox.recordVerifiedSession(auth)
        val e1 = (outbox.enqueue("run build", OutboxScope.Project(projB.id)) as EnqueueResult.Queued).entry

        val d1 = (outbox.beginNextSend(auth) as BeginSendResult.Ready).dispatch
        assertEquals(
            FinishResult.Applied,
            outbox.finishDispatch(d1.token, DispatchOutcome.Refused(OutboxRefusalReason.Expired)),
        )

        val item = outbox.pending().single()
        assertEquals(OutboxEntryStatus.Refused(OutboxRefusalReason.Expired), item.status)

        // Cannot retry a terminal refusal
        assertTrue(outbox.beginRetry(e1.id, auth) is BeginSendResult.NotAllowed)

        // Copy to draft retains immutable ask scope
        val draft = outbox.copyToDraft(e1.id)
        assertEquals(RecoveredDraft("run build", OutboxScope.Project(projB.id)), draft)

        // Discard removes locally
        assertTrue(outbox.discard(e1.id))
        assertTrue(outbox.pending().isEmpty())
    }

    @Test fun staleCompletionAfterPurgeOrIdentityChangeIsIgnored() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val auth = authority()
        outbox.recordVerifiedSession(auth)
        outbox.enqueue("in flight", OutboxScope.Global)
        val d1 = (outbox.beginNextSend(auth) as BeginSendResult.Ready).dispatch

        // Purge happens while dispatch is in flight; explicit rePair starts a fresh session.
        outbox.purge()
        outbox.rePair(authority(pairing = newPairingId))
        val e2 = (outbox.enqueue("new ask", OutboxScope.Global) as EnqueueResult.Queued).entry

        // Late finish from old dispatch must be ignored
        assertEquals(FinishResult.StaleIgnored, outbox.finishDispatch(d1.token, DispatchOutcome.Confirmed))
        assertEquals(listOf(e2), outbox.pending())
    }

    @Test fun rejectsUnsupportedReadOnlyAndVanishedProjectWithoutRetargeting() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))

        // Unsupported capability
        outbox.recordVerifiedSession(authority(capabilities = setOf(PhoneOutbox.CAPABILITY_WORKSPACE)))
        assertEquals(
            EnqueueResult.Rejected(EnqueueRejectReason.UnsupportedOrReadOnly),
            outbox.enqueue("ask", OutboxScope.Global),
        )

        // Read-only access
        outbox.recordVerifiedSession(authority(fullAccess = false))
        assertEquals(
            EnqueueResult.Rejected(EnqueueRejectReason.UnsupportedOrReadOnly),
            outbox.enqueue("ask", OutboxScope.Global),
        )

        // Full access + capabilities -> enqueue for projB
        val fullAuth = authority()
        outbox.recordVerifiedSession(fullAuth)
        assertEquals(
            EnqueueResult.Rejected(EnqueueRejectReason.ProjectNotFound),
            outbox.enqueue("ask missing", OutboxScope.Project("project/missing")),
        )
        val eB = (outbox.enqueue("for B", OutboxScope.Project(projB.id)) as EnqueueResult.Queued).entry
        val eG = (outbox.enqueue("for Global", OutboxScope.Global) as EnqueueResult.Queued).entry

        // On reconnect, projB vanished from currentProjects; must refuse rather than retarget to Global
        val withoutB = authority(projects = listOf(projA))
        val next = outbox.beginNextSend(withoutB)
        assertTrue(next is BeginSendResult.Ready)
        assertEquals(eG.id, (next as BeginSendResult.Ready).dispatch.entry.id)

        val entries = outbox.pending()
        val refusedB = entries.first { it.id == eB.id }
        assertEquals(OutboxEntryStatus.Refused(OutboxRefusalReason.ProjectMissing), refusedB.status)
    }

    @Test fun identityChangeMakesQueuedAndUncertainHomeChangedAndNeverRevivesEvenAfterOriginalVerified() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val auth = authority()
        outbox.recordVerifiedSession(auth)
        val e1 = (outbox.enqueue("queued ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        val e2 = (outbox.enqueue("uncertain ask", OutboxScope.Project(projA.id)) as EnqueueResult.Queued).entry
        val d2 = (outbox.beginNextSend(auth) as BeginSendResult.Ready).dispatch
        assertEquals(e1.id, d2.entry.id) // e1 is now Uncertain, e2 is Queued

        val blocked = outbox.onIdentityChanged()
        assertTrue(blocked.identityBlocked)
        assertFalse(blocked.offlineQueueAllowed)
        assertTrue(blocked.pending.all { it.status == OutboxEntryStatus.Refused(OutboxRefusalReason.HomeChanged) })
        assertEquals(EnqueueResult.Rejected(EnqueueRejectReason.IdentityBlocked), outbox.enqueue("blocked", OutboxScope.Global))
        assertTrue(outbox.beginNextSend(auth) is BeginSendResult.NotAllowed)

        // Original computer verifies again: new asks work, but old home_changed entries NEVER revive
        val verifiedAgain = outbox.recordVerifiedSession(auth)
        assertFalse(verifiedAgain.identityBlocked)
        assertTrue(verifiedAgain.offlineQueueAllowed)
        val oldEntries = outbox.pending()
        assertEquals(2, oldEntries.size)
        assertTrue(oldEntries.all { it.status == OutboxEntryStatus.Refused(OutboxRefusalReason.HomeChanged) })
        assertTrue(outbox.beginNextSend(auth) is BeginSendResult.None)
        assertTrue(outbox.enqueue("fresh ask", OutboxScope.Global) is EnqueueResult.Queued)
    }

    @Test fun rePairSamePinPurgesOldPendingAndHistory() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        outbox.recordVerifiedSession(authority(pairing = pairingId))
        outbox.enqueue("old pending", OutboxScope.Global)
        outbox.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("r1", 10L, "hi", "hello")))

        val afterRePair = outbox.rePair(authority(pairing = newPairingId))
        assertEquals(newPairingId, afterRePair.pairingId)
        assertTrue(afterRePair.pending.isEmpty())
        assertTrue(outbox.cachedRounds(OutboxScope.Global).isEmpty())
    }

    @Test fun lockedOrCorruptStoreFailsClosedUntilPurged() = runTest {
        val storage = FakeOutboxStorage()
        storage.lockedReason = "keystore key missing"
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))

        assertTrue(outbox.state().lockedOrCorrupt)
        assertEquals(EnqueueResult.Rejected(EnqueueRejectReason.LockedOrCorrupt), outbox.enqueue("x", OutboxScope.Global))
        assertTrue(outbox.beginNextSend(authority()) is BeginSendResult.NotAllowed)

        // Explicit purge clears the locked state
        val purged = outbox.purge()
        assertFalse(purged.lockedOrCorrupt)
    }

    @Test fun boundedHistoryDistinctlyScopesAllGlobalAndProject() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        outbox.recordVerifiedSession(authority())

        outbox.cacheRounds(OutboxScope.All, listOf(CachedConversationRound("r-all", 100L, "all u", "all r")))
        outbox.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("r-glob", 200L, "glob u", "glob r")))
        outbox.cacheRounds(OutboxScope.Project(projA.id), listOf(CachedConversationRound("r-a", 300L, "a u", null)))

        assertEquals(listOf("r-all"), outbox.cachedRounds(OutboxScope.All).map { it.id })
        assertEquals(listOf("r-glob"), outbox.cachedRounds(OutboxScope.Global).map { it.id })
        assertEquals(listOf("r-a"), outbox.cachedRounds(OutboxScope.Project(projA.id)).map { it.id })
        assertTrue(outbox.cachedRounds(OutboxScope.Project(projB.id)).isEmpty())

        // Bounded per scope
        val many = (1..PhoneOutbox.MAX_ROUNDS_PER_SCOPE + 15).map { idx ->
            CachedConversationRound("id-$idx", idx.toLong(), "u $idx", "r $idx")
        }
        val kept = outbox.cacheRounds(OutboxScope.Global, many, replace = true)
        assertEquals(PhoneOutbox.MAX_ROUNDS_PER_SCOPE, kept.size)
        // Newest first
        assertEquals((PhoneOutbox.MAX_ROUNDS_PER_SCOPE + 15).toLong(), kept.first().atMs)
    }

    @Test fun nonAsciiUtf8ByteBoundaryAndQueueCapacity() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        outbox.recordVerifiedSession(authority())

        // Blank rejected
        assertEquals(EnqueueResult.Rejected(EnqueueRejectReason.BlankText), outbox.enqueue("   \n\t ", OutboxScope.Global))

        // 4-byte emoji * 4096 = 16384 UTF-8 bytes -> accepted
        val exact = "\uD83D\uDE80".repeat(4096)
        assertEquals(16_384, exact.toByteArray(Charsets.UTF_8).size)
        val ok = outbox.enqueue(exact, OutboxScope.Global)
        assertTrue(ok is EnqueueResult.Queued)

        // 16385 UTF-8 bytes -> rejected
        val over = exact + "a"
        assertEquals(16_385, over.toByteArray(Charsets.UTF_8).size)
        assertEquals(EnqueueResult.Rejected(EnqueueRejectReason.TextTooLarge), outbox.enqueue(over, OutboxScope.Global))

        // Fill queue up to MAX_PENDING_COUNT; full queue rejects without deleting old asks
        outbox.discard((ok as EnqueueResult.Queued).entry.id)
        repeat(PhoneOutbox.MAX_PENDING_COUNT) { i ->
            assertTrue(outbox.enqueue("item $i", OutboxScope.Global) is EnqueueResult.Queued)
        }
        assertEquals(EnqueueResult.Rejected(EnqueueRejectReason.QueueFull), outbox.enqueue("overflow", OutboxScope.Global))
        assertEquals(PhoneOutbox.MAX_PENDING_COUNT, outbox.pending().size)
        assertEquals("item 0", outbox.pending().first().text)
    }

    @Test fun neverSharesDataAcrossComputersOrPhones() = runTest {
        val storage = FakeOutboxStorage()
        val a1 = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val a2 = PhoneOutbox(otherHostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val b1 = PhoneOutbox(hostPin, otherPhonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))

        a1.recordVerifiedSession(authority(host = hostPin, phone = phonePin))
        a1.enqueue("secret for host1 phone1", OutboxScope.Global)

        assertTrue(a2.pending().isEmpty())
        assertTrue(b1.pending().isEmpty())
        assertNotEquals(a1.state().pairingId, a2.state().pairingId)
    }

    @Test fun changedPairingIdFencesQueuedAndUncertainWithoutMergingProjectsAndSurvivesAToBToARestart() = runTest {
        val storage = FakeOutboxStorage()
        val outbox1 = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val authA = authority(pairing = pairingId, projects = listOf(projA))
        val authB = authority(pairing = newPairingId, projects = listOf(projB))
        outbox1.recordVerifiedSession(authA)

        val e1 = (outbox1.enqueue("first in flight", OutboxScope.Project(projA.id)) as EnqueueResult.Queued).entry
        val e2 = (outbox1.enqueue("second queued", OutboxScope.Global) as EnqueueResult.Queued).entry
        val d1 = (outbox1.beginNextSend(authA) as BeginSendResult.Ready).dispatch
        assertEquals(e1.id, d1.entry.id)

        // Same pins, changed pairing ID B: must fence queued & uncertain as HomeChanged,
        // stop active dispatch, and NOT merge B's projects.
        val afterB = outbox1.recordVerifiedSession(authB)
        assertTrue(afterB.identityBlocked)
        assertFalse(afterB.offlineQueueAllowed)
        assertNull(afterB.activeDispatchId)
        assertEquals(pairingId, afterB.pairingId)
        assertEquals(listOf(projA), afterB.projects)
        assertEquals(2, afterB.pending.size)
        assertTrue(afterB.pending.all { it.status == OutboxEntryStatus.Refused(OutboxRefusalReason.HomeChanged) })

        // Stale completion from before B's arrival must be ignored.
        assertEquals(FinishResult.StaleIgnored, outbox1.finishDispatch(d1.token, DispatchOutcome.Confirmed))

        // Restart: B remains blocked, text stays recoverable, and A verifying again cannot revive old entries.
        val outbox2 = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val stillB = outbox2.recordVerifiedSession(authB)
        assertTrue(stillB.identityBlocked)
        assertFalse(stillB.offlineQueueAllowed)
        assertEquals(listOf(projA), stillB.projects)
        assertEquals(RecoveredDraft("first in flight", OutboxScope.Project(projA.id)), outbox2.copyToDraft(e1.id))
        assertEquals(RecoveredDraft("second queued", OutboxScope.Global), outbox2.copyToDraft(e2.id))
        assertEquals(EnqueueResult.Rejected(EnqueueRejectReason.IdentityBlocked), outbox2.enqueue("blocked under B", OutboxScope.Global))
        assertTrue(outbox2.beginNextSend(authB) is BeginSendResult.NotAllowed)

        // Original A verifies again: old entries stay HomeChanged, never sent, only new asks work.
        val backToA = outbox2.recordVerifiedSession(authA)
        assertFalse(backToA.identityBlocked)
        assertTrue(backToA.offlineQueueAllowed)
        assertEquals(2, backToA.pending.size)
        assertTrue(backToA.pending.all { it.status == OutboxEntryStatus.Refused(OutboxRefusalReason.HomeChanged) })
        assertEquals(BeginSendResult.None, outbox2.beginNextSend(authA))
        assertTrue(outbox2.enqueue("fresh under A", OutboxScope.Global) is EnqueueResult.Queued)

        // Only deliberate rePair purges old state and permits B.
        val repairedB = outbox2.rePair(authB)
        assertFalse(repairedB.identityBlocked)
        assertTrue(repairedB.offlineQueueAllowed)
        assertEquals(newPairingId, repairedB.pairingId)
        assertEquals(listOf(projB), repairedB.projects)
        assertTrue(repairedB.pending.isEmpty())
    }

    @Test fun identityChangeFenceWriteFailureFailsClosedAndIgnoresStaleCompletion() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val authA = authority(pairing = pairingId, projects = listOf(projA))
        val authB = authority(pairing = newPairingId, projects = listOf(projB))
        outbox.recordVerifiedSession(authA)
        outbox.enqueue("in flight", OutboxScope.Global)
        val d1 = (outbox.beginNextSend(authA) as BeginSendResult.Ready).dispatch

        storage.failWriteMessage = "disk full /data/user/0/com.orbist.app/files/outbox"
        val failedFence = outbox.recordVerifiedSession(authB)
        assertTrue(failedFence.lockedOrCorrupt)
        assertFalse(failedFence.offlineQueueAllowed)
        assertNull(failedFence.activeDispatchId)
        assertEquals(listOf(projA), failedFence.projects)
        assertEquals(FinishResult.StaleIgnored, outbox.finishDispatch(d1.token, DispatchOutcome.Confirmed))
        assertEquals(EnqueueResult.Rejected(EnqueueRejectReason.LockedOrCorrupt), outbox.enqueue("blocked", OutboxScope.Global))
        assertTrue(outbox.beginNextSend(authA) is BeginSendResult.NotAllowed)
        assertTrue(outbox.recordVerifiedSession(authA).lockedOrCorrupt)
    }

    @Test fun rePairAndPurgeFailuresFailClosedWithoutExposingOldOrNewPairing() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val authA = authority(pairing = pairingId, projects = listOf(projA))
        val authB = authority(pairing = newPairingId, projects = listOf(projB))
        outbox.recordVerifiedSession(authA)
        outbox.enqueue("old ask", OutboxScope.Global)
        val d1 = (outbox.beginNextSend(authA) as BeginSendResult.Ready).dispatch

        // Delete failure on purge must fail closed, clear old pairing/pending, and ignore stale completion.
        storage.failDeleteMessage = "unlink failed /data/user/0/secret"
        val failedPurge = outbox.purge()
        assertTrue(failedPurge.lockedOrCorrupt)
        assertNull(failedPurge.pairingId)
        assertTrue(failedPurge.pending.isEmpty())
        assertFalse(failedPurge.offlineQueueAllowed)
        assertEquals(FinishResult.StaleIgnored, outbox.finishDispatch(d1.token, DispatchOutcome.Confirmed))

        // Delete failure on rePair must not expose old or new pairing.
        val failedRePairDelete = outbox.rePair(authB)
        assertTrue(failedRePairDelete.lockedOrCorrupt)
        assertNull(failedRePairDelete.pairingId)
        assertFalse(failedRePairDelete.offlineQueueAllowed)
        assertTrue(failedRePairDelete.projects.isEmpty())

        // Write failure on rePair after delete succeeds must also fail closed without exposing unpersisted B.
        storage.failDeleteMessage = null
        storage.failWriteMessage = "disk full /data/user/0/secret"
        val failedRePairWrite = outbox.rePair(authB)
        assertTrue(failedRePairWrite.lockedOrCorrupt)
        assertNull(failedRePairWrite.pairingId)
        assertFalse(failedRePairWrite.offlineQueueAllowed)
        assertTrue(outbox.beginNextSend(authB) is BeginSendResult.NotAllowed)
    }

    @Test fun batchOfTwoHandlesMidFlightDisconnectAndRelaunchInFifoOrderWithUncertainRetry() = runTest {
        val storage = FakeOutboxStorage()
        val outbox1 = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val auth = authority()
        outbox1.recordVerifiedSession(auth)
        val e1 = (outbox1.enqueue("first", OutboxScope.Project(projA.id)) as EnqueueResult.Queued).entry
        val e2 = (outbox1.enqueue("second", OutboxScope.Global) as EnqueueResult.Queued).entry

        // Begin first item and simulate process kill / disconnect before finishDispatch.
        val d1 = (outbox1.beginNextSend(auth) as BeginSendResult.Ready).dispatch
        assertEquals(e1.id, d1.entry.id)

        // Relaunch over same storage: e1 is Uncertain, e2 is Queued.
        val outbox2 = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val restored = outbox2.pending()
        assertEquals(listOf(e1.id, e2.id), restored.map { it.id })
        assertEquals(OutboxEntryStatus.Uncertain, restored[0].status)
        assertEquals(OutboxEntryStatus.Queued, restored[1].status)
        assertNull(outbox2.state().activeDispatchId)

        // Next send picks e2 in FIFO order.
        val d2 = (outbox2.beginNextSend(auth) as BeginSendResult.Ready).dispatch
        assertEquals(e2.id, d2.entry.id)
        assertEquals(FinishResult.Applied, outbox2.finishDispatch(d2.token, DispatchOutcome.Confirmed))

        // Explicit retry of e1 reuses exact UUID, scope, text and confirms cleanly.
        val retry = outbox2.beginRetry(e1.id, auth) as BeginSendResult.Ready
        assertEquals(e1.id, retry.dispatch.entry.id)
        assertEquals(OutboxScope.Project(projA.id), retry.dispatch.entry.scope)
        assertEquals("first", retry.dispatch.entry.text)
        assertEquals(FinishResult.Applied, outbox2.finishDispatch(retry.dispatch.token, DispatchOutcome.Confirmed))
        assertTrue(outbox2.pending().isEmpty())
    }

    @Test fun storageErrorsNeverLeakRawExceptionMessages() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        outbox.recordVerifiedSession(authority())
        storage.failWriteMessage = "ENOSPC /data/user/0/com.orbist.app/no_backup/outbox-secret.sealed"

        val err = outbox.enqueue("hello", OutboxScope.Global) as EnqueueResult.StorageError
        assertFalse(err.message.contains("/data/user/0"))
        assertFalse(err.message.contains("ENOSPC"))
    }

    @Test fun identityChangeFenceWriteFailureDurablyErasesSoRestartCannotForward() = runTest {
        val storage = FakeOutboxStorage()
        val outbox1 = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val authA = authority(pairing = pairingId, projects = listOf(projA))
        val authB = authority(pairing = newPairingId, projects = listOf(projB))
        outbox1.recordVerifiedSession(authA)
        outbox1.enqueue("do not forward after restart", OutboxScope.Global)

        storage.failWriteMessage = "disk full"
        val failedFence = outbox1.recordVerifiedSession(authB)
        assertTrue(failedFence.lockedOrCorrupt)

        // Restart over same storage with writes healthy again: old queued ask must NOT be forwarded!
        storage.failWriteMessage = null
        val outbox2 = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        assertTrue(outbox2.pending().isEmpty())
        assertTrue(outbox2.beginNextSend(authA) is BeginSendResult.NotAllowed)
        outbox2.recordVerifiedSession(authA)
        assertTrue(outbox2.beginNextSend(authA) is BeginSendResult.None)
    }

    @Test fun cacheRoundsEnforcesAggregateCapAcrossManyScopesWithoutEvictingPendingAndPreservesSurrogatePairs() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val manyProjects = (1..10).map { OutboxProject("project/$it", "P$it", "Project $it") }
        outbox.recordVerifiedSession(authority(projects = manyProjects))

        // Pending ask must never be evicted by optional cache growth.
        val queued = (outbox.enqueue("keep this pending ask", OutboxScope.Global) as EnqueueResult.Queued).entry

        // Cache 25 rounds across 10 scopes = 250 rounds; aggregate cap must keep at most MAX_TOTAL_CACHED_ROUNDS.
        var ts = 1_000L
        for (p in manyProjects) {
            val rounds = (1..25).map { idx ->
                ts += 1L
                CachedConversationRound("r-${p.id}-$idx", ts, "user $idx", "reply $idx")
            }
            outbox.cacheRounds(OutboxScope.Project(p.id), rounds)
        }
        val totalCached = manyProjects.sumOf { outbox.cachedRounds(OutboxScope.Project(it.id)).size }
        assertTrue("Expected total cached <= ${PhoneOutbox.MAX_TOTAL_CACHED_ROUNDS}, got $totalCached", totalCached <= PhoneOutbox.MAX_TOTAL_CACHED_ROUNDS)
        assertEquals(listOf(queued), outbox.pending())

        // Surrogate pair straddling MAX_ROUND_TEXT_LENGTH must not leave a dangling high surrogate.
        val boundaryText = "a".repeat(PhoneOutbox.MAX_ROUND_TEXT_LENGTH - 1) + "\uD83D\uDE00"
        val cached = outbox.cacheRounds(
            OutboxScope.Global,
            listOf(CachedConversationRound("surrogate", ts + 100L, boundaryText, boundaryText)),
        ).single()
        assertFalse(cached.userText.last().isHighSurrogate())
        assertFalse(cached.replyText!!.last().isHighSurrogate())
        assertEquals(PhoneOutbox.MAX_ROUND_TEXT_LENGTH - 1, cached.userText.length)
    }

    @Test fun authDowngradeWriteFailureDoesNotLeaveOfflineQueueAllowed() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        outbox.recordVerifiedSession(authority())
        assertTrue(outbox.state().offlineQueueAllowed)

        // Downgrade to read-only / no keyed-asks while storage write fails.
        storage.failWriteMessage = "disk full"
        val downgraded = outbox.recordVerifiedSession(authority(fullAccess = false, capabilities = emptySet()))
        assertFalse(downgraded.offlineQueueAllowed)
        assertFalse(outbox.state().offlineQueueAllowed)
        val enq = outbox.enqueue("Should be rejected", OutboxScope.Global)
        assertTrue(enq is EnqueueResult.Rejected)
    }

    @Test fun purgeClosesInstanceSoDelayedMutationsCannotResurrectData() = runTest {
        val storage = FakeOutboxStorage()
        val io = StandardTestDispatcher(testScheduler)
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = io)
        outbox.recordVerifiedSession(authority())
        val queued = (outbox.enqueue("Keep secret", OutboxScope.Global) as EnqueueResult.Queued).entry
        outbox.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("r1", 10L, "u", "r")))

        val purged = outbox.purge()
        assertFalse(purged.lockedOrCorrupt)
        assertTrue(purged.pending.isEmpty())
        // Idempotent purge.
        val purgedAgain = outbox.purge()
        assertFalse(purgedAgain.lockedOrCorrupt)

        // Delayed callbacks on the purged instance must fail closed and never write to disk.
        val lateAuth = outbox.recordVerifiedSession(authority())
        assertNull(lateAuth.pairingId)
        assertFalse(lateAuth.offlineQueueAllowed)
        assertTrue(outbox.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("r2", 20L, "late", "late"))).isEmpty())
        assertTrue(outbox.enqueue("late ask", OutboxScope.Global) is EnqueueResult.Rejected)
        assertTrue(outbox.beginNextSend(authority()) is BeginSendResult.NotAllowed)
        assertNull(outbox.copyToDraft(queued.id))
        assertFalse(outbox.discard(queued.id))
        assertEquals(OutboxReadResult.Missing, storage.read(hostPin, phonePin))
    }

    @Test fun purgePreventsResurrectionEvenWhenDeleteFailsAndOldInstanceCannotCorruptFreshInstall() = runTest {
        val storage = FakeOutboxStorage()
        val io = StandardTestDispatcher(testScheduler)
        val oldOutbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = io)
        oldOutbox.recordVerifiedSession(authority())
        oldOutbox.enqueue("Old ask", OutboxScope.Global)

        // Simulate delete failure during purge.
        val failingStorage = object : OutboxStorage by storage {
            var failDelete = true
            override suspend fun delete(hostPin: String, phonePin: String) {
                if (failDelete) throw java.io.IOException("disk busy")
                storage.delete(hostPin, phonePin)
            }
        }
        val lockedOutbox = PhoneOutbox(hostPin, phonePin, failingStorage, ioDispatcher = io)
        lockedOutbox.recordVerifiedSession(authority())
        val purged = lockedOutbox.purge()
        assertTrue(purged.lockedOrCorrupt)
        failingStorage.failDelete = false

        // Even after delete would succeed, the closed instance cannot be resurrected by delayed callbacks.
        lockedOutbox.recordVerifiedSession(authority())
        assertTrue(lockedOutbox.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("r1", 1L, "u", "r"))).isEmpty())
        assertTrue(lockedOutbox.enqueue("Should fail", OutboxScope.Global) is EnqueueResult.Rejected)

        // Fresh install / new instance on same storage; stale oldOutbox callbacks must not touch it.
        oldOutbox.purge()
        val freshOutbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = io)
        freshOutbox.recordVerifiedSession(authority(pairing = newPairingId))
        val freshEntry = (freshOutbox.enqueue("Fresh ask", OutboxScope.Global) as EnqueueResult.Queued).entry

        oldOutbox.recordVerifiedSession(authority(pairing = pairingId))
        oldOutbox.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("stale", 2L, "stale", "stale")))
        assertEquals(listOf(freshEntry), freshOutbox.pending())
        assertTrue(freshOutbox.cachedRounds(OutboxScope.Global).isEmpty())
    }

    @Test fun cacheRoundsRequiresBoundPairingAndUnblockedIdentity() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))

        // Unbound instance must not cache rounds.
        assertTrue(outbox.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("r1", 1L, "u", "r"))).isEmpty())
        assertEquals(OutboxReadResult.Missing, storage.read(hostPin, phonePin))

        // Identity-blocked instance must not cache rounds.
        outbox.recordVerifiedSession(authority())
        outbox.onIdentityChanged()
        assertTrue(outbox.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("r2", 2L, "u", "r"))).isEmpty())
        assertTrue(outbox.cachedRounds(OutboxScope.Global).isEmpty())
    }

    @Test fun verifiedReadOnlyDowngradeTurnsQueuedAndUncertainIntoTerminalRevokedAcrossRestart() = runTest {
        val storage = FakeOutboxStorage()
        val io = StandardTestDispatcher(testScheduler)
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = io)
        val full = authority(fullAccess = true)
        outbox.recordVerifiedSession(full)
        val e1 = (outbox.enqueue("First ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        val e2 = (outbox.enqueue("Second ask", OutboxScope.Global) as EnqueueResult.Queued).entry

        val d1 = (outbox.beginNextSend(full) as BeginSendResult.Ready).dispatch
        outbox.finishDispatch(d1.token, DispatchOutcome.TransportLost)

        // Verified welcome downgrades access to read-only.
        val readOnly = authority(fullAccess = false)
        val downgraded = outbox.recordVerifiedSession(readOnly)
        assertFalse(downgraded.offlineQueueAllowed)
        assertEquals(OutboxEntryStatus.Refused(OutboxRefusalReason.Revoked), downgraded.pending[0].status)
        assertEquals(OutboxEntryStatus.Refused(OutboxRefusalReason.Revoked), downgraded.pending[1].status)

        // Restart and regain full access: revoked entries never auto-forward or retry, only Copy to draft.
        val restarted = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = io)
        val restoredFull = restarted.recordVerifiedSession(full)
        assertTrue(restoredFull.offlineQueueAllowed)
        assertTrue(restarted.beginNextSend(full) is BeginSendResult.None)
        assertTrue(restarted.beginRetry(e1.id, full) is BeginSendResult.NotAllowed)
        assertEquals("First ask", restarted.copyToDraft(e1.id)?.text)
        assertEquals("Second ask", restarted.copyToDraft(e2.id)?.text)
    }

    @Test fun missingCapabilitiesHoldQueuedAsksWithoutRevoking() = runTest {
        val storage = FakeOutboxStorage()
        val io = StandardTestDispatcher(testScheduler)
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = io)
        val full = authority(fullAccess = true)
        outbox.recordVerifiedSession(full)
        val e1 = (outbox.enqueue("Hold while unsupported", OutboxScope.Global) as EnqueueResult.Queued).entry

        // Full access, but capabilities rolled back / missing.
        val unsupported = authority(fullAccess = true, capabilities = emptySet())
        val held = outbox.recordVerifiedSession(unsupported)
        assertFalse(held.offlineQueueAllowed)
        assertEquals(OutboxEntryStatus.Queued, held.pending.single().status)

        // When capabilities return, it drains normally.
        outbox.recordVerifiedSession(full)
        val ready = outbox.beginNextSend(full) as BeginSendResult.Ready
        assertEquals(e1.id, ready.dispatch.entry.id)
    }

    @Test fun copyToDraftOnlyAllowedForRefusedEntries() = runTest {
        val storage = FakeOutboxStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = StandardTestDispatcher(testScheduler))
        val full = authority()
        outbox.recordVerifiedSession(full)
        val e1 = (outbox.enqueue("Will be uncertain", OutboxScope.Global) as EnqueueResult.Queued).entry
        val e2 = (outbox.enqueue("Will be refused", OutboxScope.Global) as EnqueueResult.Queued).entry
        val e3 = (outbox.enqueue("Still queued", OutboxScope.Global) as EnqueueResult.Queued).entry

        val d1 = (outbox.beginNextSend(full) as BeginSendResult.Ready).dispatch
        outbox.finishDispatch(d1.token, DispatchOutcome.TransportLost)
        val d2 = (outbox.beginNextSend(full) as BeginSendResult.Ready).dispatch
        outbox.finishDispatch(d2.token, DispatchOutcome.Refused(OutboxRefusalReason.Expired))

        assertNull(outbox.copyToDraft(e1.id))
        assertEquals(RecoveredDraft("Will be refused", OutboxScope.Global), outbox.copyToDraft(e2.id))
        assertNull(outbox.copyToDraft(e3.id))
    }
}
