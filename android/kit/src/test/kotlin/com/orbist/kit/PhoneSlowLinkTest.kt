package com.orbist.kit

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Before
import org.junit.Test

/**
 * A slow link (I07-E19, docs/android.md "Reach"), on virtual time and the stand-in computer, with no real socket or
 * OkHttp internals: the computer's long answer trickles in as parts through a bottleneck, each part arriving well after
 * the last. Parts still arriving are the computer sending, so the one connection stays; a link that then carries nothing
 * is cut once the patience has passed. The real-socket ping round is manual (docs/acceptance.md).
 */
@OptIn(ExperimentalCoroutinesApi::class)
class PhoneSlowLinkTest {
    private val mac = JoinedMac(listOf("192.168.1.20:47623"), "a".repeat(43), "phone-1", "Studio")

    @Before fun words() = EnglishWords.use()

    private fun TestScope.session(computer: StandInComputer): PhoneSession {
        val dials = mutableListOf<PhoneSocket>(computer)
        return PhoneSession(
            mac = mac,
            dialer = { dials.removeFirstOrNull() ?: throw PhoneSocketEnded(null) },
            scope = backgroundScope,
            appVersion = "1.0.0",
            now = { testScheduler.currentTime },
            wall = { testScheduler.currentTime },
            random = { 1.0 },
            decoding = StandardTestDispatcher(testScheduler),
        )
    }

    private fun parts(frame: String, count: Int): List<String> {
        val size = frame.length / count + 1
        return frame.chunked(size)
    }

    @Test fun partsArrivingSlowlyKeepTheConnectionAndASilentLinkIsThenCut() = runTest {
        val computer = StandInComputer()
        val session = session(computer)
        session.start(); runCurrent()
        computer.welcome(0, "reload"); runCurrent()
        computer.answer(); runCurrent()
        assertEquals(PhoneReach.InReach, session.reach.value)

        val frame = """{"t":"push","seq":1,"channel":"slow","payload":"${"x".repeat(600)}"}"""
        val pieces = parts(frame, 8)
        computer.inbox.trySend("""{"t":"parts","bytes":${frame.toByteArray().size}}""")
        runCurrent()
        // Each part comes well inside the patience, but together they take several times longer than it.
        val gap = PhoneSession.PATIENCE_MS - 5_000
        for (piece in pieces) {
            advanceTimeBy(gap)
            assertNull("The link was cut while parts were still arriving", computer.cancelled)
            assertEquals(PhoneReach.InReach, session.reach.value)
            computer.inbox.trySend(piece); runCurrent()
        }
        assert(pieces.size * gap > 3 * PhoneSession.PATIENCE_MS)
        assertNull(computer.cancelled)

        // Then the link carries nothing: the silence watch cuts it after the patience.
        advanceTimeBy(PhoneSession.PATIENCE_MS + 1_500); runCurrent()
        assertEquals(1001, computer.cancelled)
        assertEquals(PhoneSession.Cut.Quiet, session.lastCut)
    }

    @Test fun aSilentLinkAfterTheHelloIsCutWithoutAnyPart() = runTest {
        val computer = StandInComputer()
        val session = session(computer)
        session.start(); runCurrent()
        computer.welcome(0, "reload"); runCurrent()
        computer.answer(); runCurrent()
        advanceTimeBy(PhoneSession.PATIENCE_MS + 1_500); runCurrent()
        assertEquals(1001, computer.cancelled)
        assertEquals(PhoneSession.Cut.Quiet, session.lastCut)
    }
}
