package com.orbist.kit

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
        override suspend fun read(hostPin: String, phonePin: String): OutboxReadResult =
            map[hostPin to phonePin]?.let { OutboxReadResult.Loaded(it) } ?: OutboxReadResult.Missing
        override suspend fun write(hostPin: String, phonePin: String, snapshot: OutboxSnapshot) {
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
}
