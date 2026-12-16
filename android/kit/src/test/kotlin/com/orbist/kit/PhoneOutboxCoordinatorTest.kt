package com.orbist.kit

import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.launch
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class PhoneOutboxCoordinatorTest {
    private val hostPin = "h".repeat(43)
    private val phonePin = "p".repeat(43)
    private val mac = JoinedMac(listOf("192.168.1.20:47623"), hostPin, "phone-1", "Studio")
    private val pairingA = "pair-A-opaque"
    private val pairingB = "pair-B-opaque"

    @Before fun words() = EnglishWords.use()

    private class MemoryStorage : OutboxStorage {
        private val map = HashMap<Pair<String, String>, OutboxSnapshot>()
        var writeGate: CompletableDeferred<Unit>? = null
        var gateOnUncertainWrite = false
        override suspend fun read(hostPin: String, phonePin: String): OutboxReadResult =
            map[hostPin to phonePin]?.let { OutboxReadResult.Loaded(it) } ?: OutboxReadResult.Missing
        override suspend fun write(hostPin: String, phonePin: String, snapshot: OutboxSnapshot) {
            if (!gateOnUncertainWrite || snapshot.pending.any { it.status == OutboxEntryStatus.Uncertain }) {
                writeGate?.await()
            }
            map[hostPin to phonePin] = snapshot
        }
        override suspend fun delete(hostPin: String, phonePin: String) {
            map.remove(hostPin to phonePin)
        }
    }

    private fun boardJson(projects: List<Pair<String, String>> = listOf("global" to "Global", "project/1" to "Observatory")): JsonElement =
        PhoneJson.obj(
            "seq" to JsonPrimitive(1),
            "tasks" to JsonArray(emptyList()),
            "projects" to JsonArray(
                projects.map { (id, name) ->
                    PhoneJson.obj("id" to JsonPrimitive(id), "name" to JsonPrimitive(name))
                },
            ),
        )

    private inner class Harness(val test: TestScope, val storage: MemoryStorage = MemoryStorage()) {
        val dials = mutableListOf<() -> PhoneSocket>()
        val io = StandardTestDispatcher(test.testScheduler)
        val outbox = PhoneOutbox(hostPin, phonePin, storage, ioDispatcher = io)
        val coordinator = PhoneOutboxCoordinator(outbox, test.backgroundScope)
        val session = PhoneSession(
            mac = mac,
            dialer = { dials.removeFirstOrNull()?.invoke() ?: throw PhoneSocketEnded(null) },
            scope = test.backgroundScope,
            appVersion = "1.0.0",
            now = { test.testScheduler.currentTime },
            wall = { test.testScheduler.currentTime },
            random = { 1.0 },
            decoding = io,
        ).also { coordinator.bind(it) }

        fun computer(): StandInComputer =
            StandInComputer(mapOf(PhoneRequest.`board`.raw to boardJson())).also { dials += { it } }

        fun connectFull(
            computer: StandInComputer,
            pairingId: String? = pairingA,
            changes: List<String> = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneSession.KEYED_ASKS_V1_CHANGE),
            access: String = "full",
        ) {
            computer.welcome(seq = 0, catchUp = "reload", access = access, changes = changes, orbistPairingId = pairingId)
            test.runCurrent()
            computer.answer()
            test.runCurrent()
        }
    }

    @Test fun queuesOfflineDrainsFifoAfterFreshBoardOmitsGlobalFocusAndRefreshesOnce() = runTest {
        val h = Harness(this)
        val c1 = h.computer()
        h.session.start()
        runCurrent()
        h.connectFull(c1)
        assertTrue(h.coordinator.state.value.offlineQueueAllowed)

        // Disconnect
        c1.cancel(1001)
        advanceTimeBy(35_000)
        runCurrent()
        assertEquals(PhoneReach.Lost, h.session.reach.value)

        // Queue two asks offline: one in project/1, one in Global.
        val r1 = h.coordinator.enqueue("Check project one", OutboxScope.Project("project/1")) as EnqueueResult.Queued
        val r2 = h.coordinator.enqueue("Check global", OutboxScope.Global) as EnqueueResult.Queued
        runCurrent()
        assertEquals(2, h.coordinator.state.value.pendingActionCount)

        // Reconnect with delayed board: drain MUST NOT start before boardFresh!
        val c2 = h.computer()
        advanceTimeBy(35_000)
        runCurrent()
        c2.welcome(
            seq = 0,
            catchUp = "reload",
            access = "full",
            changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneSession.KEYED_ASKS_V1_CHANGE),
            orbistPairingId = pairingA,
        )
        runCurrent()
        val boardInv = c2.invokes.first { it["channel"].text == PhoneRequest.`board`.raw }
        for (inv in c2.invokes) {
            if (inv["id"].whole == boardInv["id"].whole) continue
            val value: JsonElement = when (inv["channel"].text) {
                PhoneContract.cards -> StandInComputer.home
                PhoneContract.feed -> JsonArray(emptyList())
                PhoneRequest.`firstRun`.raw -> PhoneJson.obj("done" to JsonPrimitive(true))
                else -> JsonNull
            }
            c2.frame("t" to "result", "id" to inv["id"].whole, "ok" to true, "value" to value)
        }
        runCurrent()
        assertEquals(PhoneReach.CatchingUp, h.session.reach.value)
        assertFalse(h.session.boardFresh.value)
        assertTrue("No converse before boardFresh", c2.invokes.none { it["channel"].text == PhoneRequest.`converse`.raw })

        // Complete fresh board -> FIFO drain starts with r1!
        c2.frame("t" to "result", "id" to boardInv["id"].whole, "ok" to true, "value" to boardJson())
        runCurrent()

        val send1 = c2.invokes.single { it["channel"].text == PhoneRequest.`converse`.raw }
        val arg1 = send1["args"]!!.let { (it as kotlinx.serialization.json.JsonArray).single() }
        assertEquals("Check project one", arg1["text"].text)
        assertEquals("project/1", arg1["focusedProjectId"].text)
        assertEquals(r1.entry.id, arg1["key"].text)

        // Confirm r1 -> r2 goes next without focusedProjectId!
        c2.frame("t" to "result", "id" to send1["id"].whole, "ok" to true, "value" to PhoneJson.obj("ok" to JsonPrimitive(true)))
        runCurrent()

        val sends = c2.invokes.filter { it["channel"].text == PhoneRequest.`converse`.raw }
        assertEquals(2, sends.size)
        val arg2 = (sends[1]["args"] as JsonArray).single()
        assertEquals("Check global", arg2["text"].text)
        assertEquals(null, arg2["focusedProjectId"])
        assertEquals(r2.entry.id, arg2["key"].text)

        c2.frame("t" to "result", "id" to sends[1]["id"].whole, "ok" to true, "value" to PhoneJson.obj("ok" to JsonPrimitive(true)))
        runCurrent()
        c2.answer()
        runCurrent()

        assertTrue(h.coordinator.state.value.pending.isEmpty())
    }

    @Test fun droppedAckBecomesUncertainAndExplicitRetryReusesExactKey() = runTest {
        val h = Harness(this)
        val c1 = h.computer()
        h.session.start()
        runCurrent()
        h.connectFull(c1)
        c1.cancel(1001)
        runCurrent()

        val queued = h.coordinator.enqueue("Uncertain ask", OutboxScope.Project("project/1")) as EnqueueResult.Queued
        val c2 = h.computer()
        advanceTimeBy(5_000)
        runCurrent()
        h.connectFull(c2)

        val send = c2.invokes.single { it["channel"].text == PhoneRequest.`converse`.raw }
        // Socket drops before ack!
        c2.cancel(1001)
        runCurrent()

        val uncertain = h.coordinator.state.value.pending.single()
        assertEquals(OutboxEntryStatus.Uncertain, uncertain.status)

        // Reconnect: must NOT auto-retry Uncertain!
        val c3 = h.computer()
        advanceTimeBy(5_000)
        runCurrent()
        h.connectFull(c3)
        assertTrue(c3.invokes.none { it["channel"].text == PhoneRequest.`converse`.raw })

        // Explicit retry reuses exact UUID key and scope, and confirms on ok: true.
        val retryJob = launch { h.coordinator.retry(queued.entry.id, h.session) }
        runCurrent()
        val retrySend = c3.invokes.single { it["channel"].text == PhoneRequest.`converse`.raw }
        val arg = (retrySend["args"] as JsonArray).single()
        assertEquals(queued.entry.id, arg["key"].text)
        assertEquals("project/1", arg["focusedProjectId"].text)
        c3.frame("t" to "result", "id" to retrySend["id"].whole, "ok" to true, "value" to PhoneJson.obj("ok" to JsonPrimitive(true)))
        runCurrent()
        c3.answer()
        runCurrent()
        retryJob.join()

        assertTrue(h.coordinator.state.value.pending.isEmpty())
    }

    @Test fun pairingChangeFencesPendingAndNeverAutoDrainsEvenIfOriginalReconnects() = runTest {
        val h = Harness(this)
        val c1 = h.computer()
        h.session.start()
        runCurrent()
        h.connectFull(c1, pairingId = pairingA)
        c1.cancel(1001)
        runCurrent()

        h.coordinator.enqueue("Hold me", OutboxScope.Global)
        runCurrent()

        // Reconnect with different pairingId -> fences to HomeChanged, no drain!
        val c2 = h.computer()
        advanceTimeBy(5_000)
        runCurrent()
        h.connectFull(c2, pairingId = pairingB)
        assertTrue(h.coordinator.state.value.identityBlocked)
        assertEquals(OutboxEntryStatus.Refused(OutboxRefusalReason.HomeChanged), h.coordinator.state.value.pending.single().status)
        assertTrue(c2.invokes.none { it["channel"].text == PhoneRequest.`converse`.raw })

        // Even if original pairingA reconnects, held HomeChanged entry never revives or drains!
        c2.cancel(1001)
        advanceTimeBy(1_000)
        runCurrent()
        val c3 = h.computer()
        advanceTimeBy(10_000)
        runCurrent()
        h.connectFull(c3, pairingId = pairingA)
        assertFalse(h.coordinator.state.value.identityBlocked)
        assertEquals(OutboxEntryStatus.Refused(OutboxRefusalReason.HomeChanged), h.coordinator.state.value.pending.single().status)
        assertTrue(c3.invokes.none { it["channel"].text == PhoneRequest.`converse`.raw })
    }

    @Test fun refusalWithoutOkTrueOrRemoteErrorBecomesTerminalRefused() = runTest {
        val h = Harness(this)
        val c1 = h.computer()
        h.session.start()
        runCurrent()
        h.connectFull(c1)
        c1.cancel(1001)
        runCurrent()

        h.coordinator.enqueue("Bad response", OutboxScope.Global)
        val c2 = h.computer()
        advanceTimeBy(5_000)
        runCurrent()
        h.connectFull(c2)

        val send = c2.invokes.single { it["channel"].text == PhoneRequest.`converse`.raw }
        // Malicious/invalid response lacking ok: true
        c2.frame("t" to "result", "id" to send["id"].whole, "ok" to true, "value" to PhoneJson.obj("ok" to JsonPrimitive(false)))
        runCurrent()

        assertEquals(OutboxEntryStatus.Refused(OutboxRefusalReason.Invalid), h.coordinator.state.value.pending.single().status)
    }

    @Test fun delayedStoreDuringBeginNextSendDoesNotSendOverNewSocketB() = runTest {
        val storage = MemoryStorage()
        val h = Harness(this, storage)
        val c1 = h.computer()
        h.session.start()
        runCurrent()
        h.connectFull(c1)
        c1.cancel(1001)
        runCurrent()

        h.coordinator.enqueue("Ask A", OutboxScope.Global)
        runCurrent()

        // Gate store write when beginNextSend persists Uncertain.
        val gate = CompletableDeferred<Unit>()
        storage.gateOnUncertainWrite = true
        storage.writeGate = gate

        val c2 = h.computer()
        advanceTimeBy(5_000)
        runCurrent()
        h.connectFull(c2)

        // c2 has NOT sent inf:converse yet because beginNextSend is suspended on store IO.
        assertTrue(c2.invokes.none { it["channel"].text == PhoneRequest.`converse`.raw })

        // Socket A drops and socket B connects with read-only access while store IO is still suspended!
        c2.cancel(1001)
        runCurrent()
        val c3 = h.computer()
        advanceTimeBy(5_000)
        runCurrent()
        h.connectFull(c3, access = "read")

        // Release store IO gate: drainOnce for c2 MUST NOT forward A's text over c3!
        storage.writeGate = null
        gate.complete(Unit)
        runCurrent()

        assertTrue(c2.invokes.none { it["channel"].text == PhoneRequest.`converse`.raw })
        assertTrue(c3.invokes.none { it["channel"].text == PhoneRequest.`converse`.raw })
    }

    @Test fun boardOnlyPushRemovingProjectUpdatesAuthorityAndRefusesQueuedAsk() = runTest {
        val storage = MemoryStorage()
        val h = Harness(this, storage)
        val c1 = h.computer()
        h.session.start()
        runCurrent()
        h.connectFull(c1)
        c1.cancel(1001)
        runCurrent()

        h.coordinator.enqueue("First global", OutboxScope.Global)
        h.coordinator.enqueue("For removed project", OutboxScope.Project("project/1"))
        runCurrent()

        val gate = CompletableDeferred<Unit>()
        storage.gateOnUncertainWrite = true
        storage.writeGate = gate

        val c2 = h.computer()
        advanceTimeBy(5_000)
        runCurrent()
        h.connectFull(c2)

        // While beginNextSend is suspended on Global item, host pushes board-only update removing project/1!
        c2.frame(
            "t" to "push",
            "seq" to 1,
            "channel" to "inf:tasks",
            "payload" to boardJson(projects = listOf("global" to "Global")),
        )
        runCurrent()

        // Release store IO and answer Global send.
        storage.writeGate = null
        gate.complete(Unit)
        runCurrent()

        val sends = c2.invokes.filter { it["channel"].text == PhoneRequest.`converse`.raw }
        assertEquals(1, sends.size)
        assertEquals("First global", sends.single()["args"].list.first()["text"].text)
        c2.frame("t" to "result", "id" to sends.single()["id"].whole, "ok" to true, "value" to PhoneJson.obj("ok" to JsonPrimitive(true)))
        runCurrent()

        // Removed project item must be refused (ProjectMissing), never sent, and authority projects updated.
        val remaining = h.coordinator.state.value.pending.single()
        assertEquals("For removed project", remaining.text)
        assertEquals(OutboxEntryStatus.Refused(OutboxRefusalReason.ProjectMissing), remaining.status)
        assertEquals(listOf("global"), h.coordinator.state.value.projects.map { it.id })
    }

    @Test fun networkReturningWhileEnqueueSuspendsDrainsWithoutAnotherReconnect() = runTest {
        val storage = MemoryStorage()
        val h = Harness(this, storage)
        val c1 = h.computer()
        h.session.start()
        runCurrent()
        h.connectFull(c1)
        c1.cancel(1001)
        runCurrent()

        val gate = CompletableDeferred<Unit>()
        storage.writeGate = gate
        val enqJob = launch { h.coordinator.enqueue("While reconnecting", OutboxScope.Global) }
        runCurrent()

        // Network returns and board becomes fresh BEFORE enqueue finishes writing!
        val c2 = h.computer()
        advanceTimeBy(5_000)
        runCurrent()
        h.connectFull(c2)
        assertTrue(c2.invokes.none { it["channel"].text == PhoneRequest.`converse`.raw })

        // Now enqueue finishes; coordinator must drain immediately without needing another disconnect/reconnect.
        storage.writeGate = null
        gate.complete(Unit)
        runCurrent()
        enqJob.join()

        val sends = c2.invokes.filter { it["channel"].text == PhoneRequest.`converse`.raw }
        assertEquals(1, sends.size)
        assertEquals("While reconnecting", sends.single()["args"].list.first()["text"].text)
    }

    @Test fun unbindAndPurgeDoNotRetainOldSessionCallbacks() = runTest {
        val h = Harness(this)
        val c1 = h.computer()
        h.session.start()
        runCurrent()
        h.connectFull(c1)

        h.coordinator.unbind(h.session)
        h.session.onIdentityChanged?.invoke()
        runCurrent()
        assertFalse(h.coordinator.state.value.identityBlocked)

        // Re-bind then purge must also detach callbacks.
        h.coordinator.bind(h.session)
        h.coordinator.purge()
        runCurrent()
        h.session.onIdentityChanged?.invoke()
        runCurrent()
        assertFalse(h.coordinator.state.value.identityBlocked)
    }

    @Test fun retryRecomputesAuthorityAfterAcquiringSendMutex() = runTest {
        val storage = MemoryStorage()
        val h = Harness(this, storage)
        val c1 = h.computer()
        h.session.start()
        runCurrent()
        h.connectFull(c1)
        c1.cancel(1001)
        runCurrent()

        val queued = (h.coordinator.enqueue("First ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        runCurrent()

        val c2 = h.computer()
        advanceTimeBy(5_000)
        runCurrent()
        h.connectFull(c2)
        val firstSend = c2.invokes.single { it["channel"].text == PhoneRequest.`converse`.raw }

        // While sendMutex is held by firstSend, enqueue/prepare an uncertain item? Better: disconnect while retry waits on sendMutex!
        // Start retry while boardFresh is true; retry will wait on sendMutex.
        var retryResult: BeginSendResult? = null
        val retryJob = launch {
            retryResult = h.coordinator.retry(queued.id, h.session)
        }
        runCurrent()

        // Now c2 disconnects (boardFresh becomes false) BEFORE sendMutex is released!
        c2.cancel(1001)
        runCurrent()
        retryJob.join()

        assertTrue("Expected NotAllowed after disconnect, got $retryResult", retryResult is BeginSendResult.NotAllowed)
    }

    @Test fun purgeCancelsSessionJobsAndRejectsSubsequentBindAndCacheRounds() = runTest {
        val storage = MemoryStorage()
        val h = Harness(this, storage)
        val c1 = h.computer()
        h.session.start()
        runCurrent()
        h.connectFull(c1)
        h.coordinator.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("r1", 10L, "u", "r")))
        assertEquals(1, h.coordinator.cachedRounds(OutboxScope.Global).size)

        h.coordinator.purge()
        runCurrent()

        // Re-binding or calling cacheRounds after purge must fail closed.
        h.coordinator.bind(h.session)
        assertTrue(h.coordinator.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("r2", 20L, "late", "late"))).isEmpty())
        assertEquals(OutboxReadResult.Missing, storage.read(hostPin, phonePin))
    }
}
