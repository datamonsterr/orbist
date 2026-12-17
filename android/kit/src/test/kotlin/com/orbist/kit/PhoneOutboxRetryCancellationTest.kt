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
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class PhoneOutboxRetryCancellationTest {
    private val hostPin = "h".repeat(43)
    private val phonePin = "p".repeat(43)
    private val mac = JoinedMac(listOf("192.168.1.20:47623"), hostPin, "phone-1", "Studio")

    @Before fun words() = EnglishWords.use()

    private class HeldStorage : OutboxStorage {
        private val map = HashMap<Pair<String, String>, OutboxSnapshot>()
        val holds = ArrayDeque<CompletableDeferred<Unit>>()
        override suspend fun read(hostPin: String, phonePin: String): OutboxReadResult =
            map[hostPin to phonePin]?.let { OutboxReadResult.Loaded(it) } ?: OutboxReadResult.Missing
        override suspend fun write(hostPin: String, phonePin: String, snapshot: OutboxSnapshot) {
            holds.removeFirstOrNull()?.await()
            map[hostPin to phonePin] = snapshot
        }
        override suspend fun delete(hostPin: String, phonePin: String) {
            map.remove(hostPin to phonePin)
        }
    }

    private fun boardJson(): JsonElement = PhoneJson.obj(
        "seq" to JsonPrimitive(1),
        "tasks" to JsonArray(emptyList()),
        "projects" to JsonArray(listOf(PhoneJson.obj("id" to JsonPrimitive("global"), "name" to JsonPrimitive("Global")))),
    )

    private inner class Harness(val test: TestScope) {
        val storage = HeldStorage()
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

        fun dial(): StandInComputer =
            StandInComputer(mapOf(PhoneRequest.`board`.raw to boardJson())).also { dials += { it } }

        fun welcome(computer: StandInComputer): StandInComputer {
            computer.welcome(
                seq = 0,
                catchUp = "reload",
                access = "full",
                changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneSession.KEYED_ASKS_V1_CHANGE),
                orbistPairingId = "pair-A-opaque",
            )
            test.runCurrent()
            computer.answer()
            test.runCurrent()
            return computer
        }

        fun reconnect(): StandInComputer {
            val computer = dial()
            test.advanceTimeBy(5_000)
            test.runCurrent()
            return welcome(computer)
        }
    }

    private fun StandInComputer.converses() = invokes.filter { it["channel"].text == PhoneRequest.`converse`.raw }

    @Test fun cancellingRetryWhileOutboxIsBusyReleasesTheDispatchLease() = runTest {
        val h = Harness(this)
        val first = h.dial()
        h.session.start()
        runCurrent()
        h.welcome(first).cancel(1001)
        runCurrent()

        val ask = (h.coordinator.enqueue("Held ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        runCurrent()
        val dropped = h.reconnect()
        assertEquals(1, dropped.converses().size)
        dropped.cancel(1001)
        runCurrent()
        assertEquals(OutboxEntryStatus.Uncertain, h.outbox.state().pending.single().status)
        assertNull(h.outbox.state().activeDispatchId)

        val live = h.reconnect()
        assertTrue(live.converses().isEmpty())

        val retryWrite = CompletableDeferred<Unit>()
        h.storage.holds.addLast(retryWrite)
        val retryJob = launch { h.coordinator.retry(ask.id, h.session) }
        runCurrent()

        val cacheWrite = CompletableDeferred<Unit>()
        h.storage.holds.addLast(cacheWrite)
        val cacheJob = launch {
            h.coordinator.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("round-1", 10L, "you", "reply")))
        }
        runCurrent()

        retryWrite.complete(Unit)
        runCurrent()
        assertTrue("retry must still be waiting on the busy outbox", retryJob.isActive)
        assertTrue(live.converses().isEmpty())

        retryJob.cancel()
        runCurrent()
        cacheWrite.complete(Unit)
        runCurrent()
        cacheJob.join()

        assertTrue(live.converses().isEmpty())
        assertEquals(OutboxEntryStatus.Uncertain, h.outbox.state().pending.single().status)
        assertNull("a cancelled retry must not keep the dispatch lease", h.outbox.state().activeDispatchId)

        val later = (h.coordinator.enqueue("Later ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        runCurrent()
        assertEquals(listOf(later.id), live.converses().map { (it["args"] as JsonArray).single()["key"].text })
    }

    @Test fun cancellingRetryDuringFinishPreservesConfirmedOutcomeAndReleasesLease() = runTest {
        val h = Harness(this)
        val first = h.dial()
        h.session.start()
        runCurrent()
        h.welcome(first).cancel(1001)
        runCurrent()

        val ask = (h.coordinator.enqueue("Held ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        runCurrent()
        val dropped = h.reconnect()
        assertEquals(1, dropped.converses().size)
        dropped.cancel(1001)
        runCurrent()

        val live = h.reconnect()
        val retryJob = launch { h.coordinator.retry(ask.id, h.session) }
        runCurrent()
        val retrySend = live.converses().single()

        val cacheWrite = CompletableDeferred<Unit>()
        h.storage.holds.addLast(cacheWrite)
        val cacheJob = launch {
            h.coordinator.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("round-1", 10L, "you", "reply")))
        }
        runCurrent()

        live.frame("t" to "result", "id" to retrySend["id"].whole, "ok" to true, "value" to PhoneJson.obj("ok" to JsonPrimitive(true)))
        runCurrent()
        assertTrue("retry must be waiting in finishDispatch on busy outbox", retryJob.isActive)

        retryJob.cancel()
        runCurrent()
        cacheWrite.complete(Unit)
        runCurrent()
        cacheJob.join()
        retryJob.join()

        assertTrue(retryJob.isCancelled)
        assertTrue("confirmed entry must be removed even if cancelled during finish", h.outbox.state().pending.isEmpty())
        assertNull(h.outbox.state().activeDispatchId)

        val later = (h.coordinator.enqueue("Later ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        runCurrent()
        assertEquals(listOf(ask.id, later.id), live.converses().map { (it["args"] as JsonArray).single()["key"].text })
    }

    @Test fun cancellingRetryDuringFinishPreservesRefusedOutcomeAndReleasesLease() = runTest {
        val h = Harness(this)
        val first = h.dial()
        h.session.start()
        runCurrent()
        h.welcome(first).cancel(1001)
        runCurrent()

        val ask = (h.coordinator.enqueue("Held ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        runCurrent()
        val dropped = h.reconnect()
        dropped.cancel(1001)
        runCurrent()

        val live = h.reconnect()
        val retryJob = launch { h.coordinator.retry(ask.id, h.session) }
        runCurrent()
        val retrySend = live.converses().single()

        val cacheWrite = CompletableDeferred<Unit>()
        h.storage.holds.addLast(cacheWrite)
        val cacheJob = launch {
            h.coordinator.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("round-1", 10L, "you", "reply")))
        }
        runCurrent()

        live.frame("t" to "result", "id" to retrySend["id"].whole, "ok" to true, "value" to PhoneJson.obj("ok" to JsonPrimitive(false)))
        runCurrent()
        assertTrue(retryJob.isActive)

        retryJob.cancel()
        runCurrent()
        cacheWrite.complete(Unit)
        runCurrent()
        cacheJob.join()
        retryJob.join()

        assertTrue(retryJob.isCancelled)
        assertEquals(OutboxEntryStatus.Refused(OutboxRefusalReason.Invalid), h.outbox.state().pending.single().status)
        assertNull(h.outbox.state().activeDispatchId)

        val later = (h.coordinator.enqueue("Later ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        runCurrent()
        assertEquals(listOf(ask.id, later.id), live.converses().map { (it["args"] as JsonArray).single()["key"].text })
    }

    @Test fun cancellingAutoDrainWhileOutboxIsBusyReleasesTheDispatchLease() = runTest {
        val h = Harness(this)
        val first = h.dial()
        h.session.start()
        runCurrent()
        h.welcome(first).cancel(1001)
        runCurrent()

        val ask = (h.coordinator.enqueue("Queued ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        runCurrent()

        val recordWrite = CompletableDeferred<Unit>().apply { complete(Unit) }
        val drainBeginWrite = CompletableDeferred<Unit>()
        h.storage.holds.addLast(recordWrite)
        h.storage.holds.addLast(drainBeginWrite)

        val live = h.reconnect()
        assertTrue(live.converses().isEmpty())

        val cacheWrite = CompletableDeferred<Unit>()
        h.storage.holds.addLast(cacheWrite)
        val cacheJob = launch {
            h.coordinator.cacheRounds(OutboxScope.Global, listOf(CachedConversationRound("round-1", 10L, "you", "reply")))
        }
        runCurrent()

        drainBeginWrite.complete(Unit)
        runCurrent()
        assertTrue(live.converses().isEmpty())

        h.coordinator.unbind(h.session)
        runCurrent()
        cacheWrite.complete(Unit)
        runCurrent()
        cacheJob.join()

        assertTrue(live.converses().isEmpty())
        assertEquals(OutboxEntryStatus.Uncertain, h.outbox.state().pending.single().status)
        assertNull("a cancelled auto-drain must not keep the dispatch lease", h.outbox.state().activeDispatchId)

        h.coordinator.bind(h.session)
        runCurrent()
        val later = (h.coordinator.enqueue("Later ask", OutboxScope.Global) as EnqueueResult.Queued).entry
        runCurrent()
        assertEquals(listOf(later.id), live.converses().map { (it["args"] as JsonArray).single()["key"].text })
        assertEquals(setOf(ask.id, later.id), h.outbox.state().pending.map { it.id }.toSet())
    }
}
