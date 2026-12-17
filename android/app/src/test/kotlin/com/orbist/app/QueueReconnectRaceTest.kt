package com.orbist.app

import android.app.Application
import android.graphics.Bitmap
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.pressKey
import androidx.compose.ui.test.requestFocus
import androidx.compose.ui.test.withKeyDown
import androidx.compose.foundation.text.input.setTextAndPlaceCursorAtEnd
import androidx.test.core.app.ApplicationProvider
import com.orbist.kit.JoinedMac
import com.orbist.kit.OutboxProject
import com.orbist.kit.OutboxReadResult
import com.orbist.kit.OutboxScope
import com.orbist.kit.OutboxSnapshot
import com.orbist.kit.OutboxStorage
import com.orbist.kit.PhoneOutbox
import com.orbist.kit.PhoneOutboxCoordinator
import com.orbist.kit.PhoneReach
import com.orbist.kit.PhoneRequest
import com.orbist.kit.PhoneSession
import com.orbist.kit.PhoneSocketEnded
import com.orbist.kit.PhoneWords
import com.orbist.kit.StandInComputer
import com.orbist.kit.VerifiedAuthority
import com.orbist.kit.get
import com.orbist.kit.text
import com.orbist.kit.whole
import dev.chrisbanes.haze.HazeState
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.runBlocking
import kotlinx.serialization.json.JsonArray
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode
import org.robolectric.shadows.ShadowLooper
import java.util.concurrent.TimeUnit

/**
 * The boundary between an explicit Queue tap and the durable queued record: while the write is still suspended the
 * phone regains a full live session. The queued words must not also leave by the online Send button or Ctrl+Enter, even
 * after the composer leaves and comes back, and exactly one record is persisted once the write lands.
 */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h720dp-xxhdpi")
class QueueReconnectRaceTest {
    @get:Rule val compose = createComposeRule()

    private val context: Application = ApplicationProvider.getApplicationContext()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val hostPin = "a".repeat(43)
    private val phonePin = "p".repeat(43)
    private val mac = JoinedMac(listOf("192.168.1.20:47623"), hostPin, "phone-1", "Studio")
    private val gate = CompletableDeferred<Unit>()

    @Before fun words() { PhoneWords.source = ResourceWords(context.resources, context.packageName) }

    // A failing assertion must not leave the queue write suspended forever.
    @After fun end() { gate.complete(Unit); scope.cancel() }

    private fun until(condition: () -> Boolean) = compose.waitUntil(5_000) {
        ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS)
        condition()
    }

    /** Lets every launched send reach the stand-in before a negative check; no wall-clock waits. */
    private fun settle() = repeat(3) {
        ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS)
        compose.waitForIdle()
    }

    private class FakeStorage(var writeGate: CompletableDeferred<Unit>? = null) : OutboxStorage {
        val map = HashMap<Pair<String, String>, OutboxSnapshot>()
        override suspend fun read(hostPin: String, phonePin: String): OutboxReadResult =
            map[hostPin to phonePin]?.let { OutboxReadResult.Loaded(it) } ?: OutboxReadResult.Missing
        override suspend fun write(hostPin: String, phonePin: String, snapshot: OutboxSnapshot) {
            writeGate?.await()
            map[hostPin to phonePin] = snapshot
        }
        override suspend fun delete(hostPin: String, phonePin: String) { map.remove(hostPin to phonePin) }
    }

    private fun auth() = VerifiedAuthority(
        hostPin = hostPin,
        phonePin = phonePin,
        pairingId = "pair-1",
        fullAccess = true,
        capabilities = setOf(PhoneOutbox.CAPABILITY_WORKSPACE, PhoneOutbox.CAPABILITY_KEYED_ASKS),
        projects = listOf(OutboxProject("project/1", "OBS", "Observatory")),
        contactAtMs = 1_000L,
    )

    /** The same home, pairing and keys, in reach with full access (as WorkspaceScopeAndDraftsTest.startInReach). */
    private fun live(computer: StandInComputer): PhoneSession {
        val session = PhoneSession(mac, { computer }, scope, appVersion = "1.0.0", decoding = Dispatchers.Main)
        session.start()
        until { computer.sent.isNotEmpty() }
        computer.welcome(
            seq = 0,
            catchUp = "reload",
            changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneSession.KEYED_ASKS_V1_CHANGE),
            orbistPairingId = "pair-1",
        )
        until { computer.invokes.size >= 7 }
        computer.answer(cards = JsonArray(emptyList()))
        until { session.reach.value == PhoneReach.InReach }
        return session
    }

    private fun conversed(computer: StandInComputer, words: String) =
        computer.invokes.filter { it["channel"].text == PhoneRequest.`converse`.raw && words in it["args"].toString() }

    private fun persisted(storage: FakeStorage) =
        (runBlocking { storage.read(hostPin, phonePin) } as OutboxReadResult.Loaded).snapshot.pending

    /** Every online way out the user has: the Send button if shown (a disabled one ignores the click) and Ctrl+Enter. */
    private fun tryToSendOnline() {
        if (compose.onAllNodesWithTag("send-button").fetchSemanticsNodes().isNotEmpty()) {
            compose.onNodeWithTag("send-button").performClick()
        }
        compose.onNodeWithTag("message-input").requestFocus()
            .performKeyInput { withKeyDown(Key.CtrlLeft) { pressKey(Key.Enter) } }
        settle()
    }

    @Test fun queuedWordsCannotAlsoGoOnlineWhileTheQueueWriteIsSuspended() {
        val queued = "Queued ask 7c1e"
        val storage = FakeStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage)
        val coordinator = PhoneOutboxCoordinator(outbox, scope)
        runBlocking { outbox.recordVerifiedSession(auth()); coordinator.refreshState() }

        val computer = StandInComputer()
        val online = live(computer)
        val offline = PhoneSession(mac, { throw PhoneSocketEnded(null) }, scope, "1.0.0")
        val draft = MessageDraft()
        draft.photos.add(PhonePhoto.of(Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888)))
        var session by mutableStateOf(offline)
        var shown by mutableStateOf(true)

        compose.setContent {
            PhoneLook {
                if (shown) MessageBox(
                    session = session,
                    draft = draft,
                    focus = "project/1",
                    hint = { emptyMap() },
                    haze = HazeState(),
                    frosted = false,
                    over = null,
                    openConversation = {},
                    outbox = coordinator,
                )
            }
        }

        // Offline, explicitly queue the words; the durable write is held at the gate.
        compose.onNodeWithTag("message-input").performTextInput(queued)
        storage.writeGate = gate
        compose.onNodeWithTag("queue-ask").performClick()
        settle()
        assertEquals("the words stay in the box until the queue is durable", queued, draft.text.text.toString())
        assertTrue("nothing is durable yet", persisted(storage).isEmpty())

        // The full live session returns while the write is still suspended: the same home, draft and keys.
        session = online
        settle()
        assertTrue("guard: the live session is in reach and may message", online.reach.value == PhoneReach.InReach && online.canMessage.value)
        assertNull("guard: changes are on", online.changesOff.value)
        tryToSendOnline()
        assertEquals("queued words left online while their queue write was in flight", emptyList<Any>(), conversed(computer, queued))

        // The composer goes away and comes back (a sheet, a tab, a rotation) with the write still suspended.
        shown = false
        settle()
        shown = true
        settle()
        tryToSendOnline()
        assertEquals("queued words left online after the composer came back", emptyList<Any>(), conversed(computer, queued))

        // The user keeps typing; then the write lands: exactly one record, photos and the later words kept.
        compose.onNodeWithTag("message-input").performTextInput(" and later words")
        gate.complete(Unit)
        until { coordinator.state.value.pending.size == 1 }
        val record = persisted(storage).single()
        assertEquals(queued, record.text)
        assertEquals(OutboxScope.Project("project/1"), record.scope)
        assertEquals(1, draft.photos.size)
        assertEquals("$queued and later words", draft.text.text.toString())
        assertEquals(emptyList<Any>(), conversed(computer, queued))

        // Control: the same composer on the same live session does send new words online once the queue is durable,
        // so the checks above did not pass only because the session or the field was dead.
        draft.photos.clear()
        draft.text.setTextAndPlaceCursorAtEnd("Fresh words 7c1e")
        compose.onNodeWithTag("send-button").performClick()
        until { conversed(computer, "Fresh words 7c1e").size == 1 }
        val fresh = conversed(computer, "Fresh words 7c1e").single()
        computer.frame("t" to "result", "id" to fresh["id"].whole, "ok" to true, "value" to mapOf("ok" to true))
        settle()
        assertEquals(emptyList<Any>(), conversed(computer, queued))
        assertEquals(1, persisted(storage).size)
    }
}
