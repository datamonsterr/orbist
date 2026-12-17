package com.orbist.app

import android.app.Application
import android.content.Context
import android.graphics.Bitmap
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.ui.unit.dp
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.getBoundsInRoot
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.test.core.app.ApplicationProvider
import com.orbist.kit.CachedConversationRound
import com.orbist.kit.EnqueueResult
import com.orbist.kit.JoinedMac
import com.orbist.kit.OutboxEntryStatus
import com.orbist.kit.OutboxProject
import com.orbist.kit.OutboxReadResult
import com.orbist.kit.OutboxRefusalReason
import com.orbist.kit.OutboxScope
import com.orbist.kit.OutboxSnapshot
import com.orbist.kit.OutboxStorage
import com.orbist.kit.PhoneContract
import com.orbist.kit.PhoneJson
import com.orbist.kit.PhoneOutbox
import com.orbist.kit.PhoneOutboxCoordinator
import com.orbist.kit.PhoneReach
import com.orbist.kit.PhoneRequest
import com.orbist.kit.PhoneSession
import com.orbist.kit.PhoneSocket
import com.orbist.kit.PhoneSocketEnded
import com.orbist.kit.PhoneWords
import com.orbist.kit.RecoveredDraft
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
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonPrimitive
import org.junit.After
import org.junit.Assert.assertEquals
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

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h720dp-xxhdpi")
class OfflineQueueAndConversationTest {
    @get:Rule val compose = createComposeRule()

    private val context: Application = ApplicationProvider.getApplicationContext()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val hostPin = "a".repeat(43)
    private val phonePin = "p".repeat(43)
    private val mac = JoinedMac(listOf("192.168.1.20:47623"), hostPin, "phone-1", "Studio")
    private val proj1 = OutboxProject("project/1", "OBS", "Observatory")
    private val proj2 = OutboxProject("project/2", "BCN", "Beacon")

    @Before fun setup() {
        PhoneWords.source = ResourceWords(context.resources, context.packageName)
    }

    @After fun teardown() {
        scope.cancel()
    }

    private fun until(condition: () -> Boolean) = compose.waitUntil(5_000) {
        ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS)
        condition()
    }

    private class FakeStorage(
        var writeGate: CompletableDeferred<Unit>? = null,
    ) : OutboxStorage {
        private val map = HashMap<Pair<String, String>, OutboxSnapshot>()
        override suspend fun read(hostPin: String, phonePin: String): OutboxReadResult =
            map[hostPin to phonePin]?.let { OutboxReadResult.Loaded(it) } ?: OutboxReadResult.Missing
        override suspend fun write(hostPin: String, phonePin: String, snapshot: OutboxSnapshot) {
            writeGate?.await()
            map[hostPin to phonePin] = snapshot
        }
        override suspend fun delete(hostPin: String, phonePin: String) {
            map.remove(hostPin to phonePin)
        }
    }

    private fun auth(
        fullAccess: Boolean = true,
        capabilities: Set<String> = setOf(PhoneOutbox.CAPABILITY_WORKSPACE, PhoneOutbox.CAPABILITY_KEYED_ASKS),
        pairingId: String = "pair-1",
        projects: List<OutboxProject> = listOf(proj1, proj2),
    ) = VerifiedAuthority(
        hostPin = hostPin,
        phonePin = phonePin,
        pairingId = pairingId,
        fullAccess = fullAccess,
        capabilities = capabilities,
        projects = projects,
        contactAtMs = 1_000L,
    )

    @Test fun queueButtonShownOnlyWhenPreviouslyVerifiedFullWithCapabilitiesAndNowOffline() {
        val storage = FakeStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage)
        val coordinator = PhoneOutboxCoordinator(outbox, scope)
        runBlocking { coordinator.refreshState() }

        val session = PhoneSession(mac, { throw PhoneSocketEnded(null) }, scope, "1.0.0")
        val draft = MessageDraft()

        compose.setContent {
            PhoneLook {
                MessageBox(
                    session = session,
                    draft = draft,
                    focus = null,
                    hint = { emptyMap() },
                    haze = HazeState(),
                    frosted = false,
                    over = null,
                    openConversation = {},
                    outbox = coordinator,
                )
            }
        }

        // Before any verified session -> queue-ask must NOT be shown.
        compose.waitForIdle()
        assertEquals(0, compose.onAllNodesWithTag("queue-ask").fetchSemanticsNodes().size)

        // Read-only session -> queue-ask must NOT be shown.
        runBlocking { outbox.recordVerifiedSession(auth(fullAccess = false)); coordinator.refreshState() }
        compose.waitForIdle()
        assertEquals(0, compose.onAllNodesWithTag("queue-ask").fetchSemanticsNodes().size)

        // Full access + both capabilities + pairingId -> queue-ask IS shown!
        runBlocking { outbox.recordVerifiedSession(auth(fullAccess = true)); coordinator.refreshState() }
        until { compose.onAllNodesWithTag("queue-ask").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("queue-ask").assertIsDisplayed().assertIsNotEnabled()

        compose.onNodeWithTag("message-input").performTextInput("Check offline")
        compose.onNodeWithTag("queue-ask").assertIsEnabled()

        // Identity blocked -> queue-ask must disappear!
        runBlocking { coordinator.onIdentityChanged() }
        until { compose.onAllNodesWithTag("queue-ask").fetchSemanticsNodes().isEmpty() }
    }

    @Test fun explicitQueueTapPersistsBeforeClearingPreservesPhotosAndDoesNotClobberNewDraftOnSlowWrite() {
        val storage = FakeStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage)
        val coordinator = PhoneOutboxCoordinator(outbox, scope)
        runBlocking { outbox.recordVerifiedSession(auth()); coordinator.refreshState() }

        val session = PhoneSession(mac, { throw PhoneSocketEnded(null) }, scope, "1.0.0")
        val draft = MessageDraft()
        draft.photos.add(PhonePhoto.of(Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888)))

        compose.setContent {
            PhoneLook {
                MessageBox(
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

        compose.onNodeWithTag("message-input").performTextInput("First ask")
        // Block write to simulate slow persistence while user keeps typing!
        val gate = CompletableDeferred<Unit>()
        storage.writeGate = gate

        compose.onNodeWithTag("queue-ask").performClick()
        compose.waitForIdle()
        // Before persistence finishes, text is NOT cleared yet.
        assertEquals("First ask", draft.text.text.toString())

        // User types a new draft while persistence is still in flight.
        compose.onNodeWithTag("message-input").performTextInput(" + more")
        gate.complete(Unit)
        until { coordinator.state.value.pending.size == 1 }

        // Queued entry has the immutable snapshot ("First ask") in project/1.
        val entry = coordinator.state.value.pending.single()
        assertEquals("First ask", entry.text)
        assertEquals(OutboxScope.Project("project/1"), entry.scope)
        // Photos are preserved in draft, and user's modified text was NOT clobbered!
        assertEquals(1, draft.photos.size)
        assertTrue(draft.text.text.toString().contains("+ more"))
    }

    @Test fun conversationSheetShowsPendingAsksOnlyInEverythingWithCopyAndDiscardConfirm() {
        val storage = FakeStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage)
        val coordinator = PhoneOutboxCoordinator(outbox, scope)
        runBlocking {
            outbox.recordVerifiedSession(auth())
            outbox.enqueue("Uncertain ask", OutboxScope.Global)
            outbox.enqueue("Refused ask", OutboxScope.Project("project/1"))
            outbox.enqueue("Waiting ask", OutboxScope.Project("project/1"))
            val d1 = outbox.beginNextSend(auth())
            if (d1 is com.orbist.kit.BeginSendResult.Ready) {
                outbox.finishDispatch(d1.dispatch.token, com.orbist.kit.DispatchOutcome.TransportLost)
            }
            val d2 = outbox.beginNextSend(auth())
            if (d2 is com.orbist.kit.BeginSendResult.Ready) {
                outbox.finishDispatch(d2.dispatch.token, com.orbist.kit.DispatchOutcome.Refused(com.orbist.kit.OutboxRefusalReason.Expired))
            }
            coordinator.refreshState()
        }

        val session = PhoneSession(mac, { throw PhoneSocketEnded(null) }, scope, "1.0.0")
        val focus = ProjectFocus(
            board = null,
            pills = com.orbist.kit.PhoneProjectFocus.Pills(
                listOf(com.orbist.kit.PhoneProjectFocus.Pill("project/1", "OBS", "Observatory", 0, 0, 0)),
                0, 0, 0,
            ),
            focus = null,
            letThrough = com.orbist.kit.PhoneProjectFocus.LetThrough(),
            pick = {},
            point = {},
        )
        var copied: com.orbist.kit.RecoveredDraft? = null

        compose.setContent {
            PhoneLook {
                ConversationSheet(
                    session = session,
                    focus = focus,
                    frosted = false,
                    onClose = {},
                    outbox = coordinator,
                    onCopyToDraft = { copied = it },
                )
            }
        }

        // Everything tab shows pending-asks.
        compose.onNodeWithTag("pending-asks").assertIsDisplayed()
        compose.onNodeWithText("Waiting ask").assertIsDisplayed()
        compose.onNodeWithText("Uncertain ask").assertIsDisplayed()

        // Cards tab hides pending-asks.
        compose.onNodeWithTag("conversation-show-cards").performClick()
        compose.waitForIdle()
        assertEquals(0, compose.onAllNodesWithTag("pending-asks").fetchSemanticsNodes().size)

        // Back to Everything: Copy is offered ONLY for terminal Refused entries (never Queued/Uncertain).
        compose.onNodeWithTag("conversation-show-everything").performClick()
        compose.waitForIdle()
        assertEquals(1, compose.onAllNodesWithTag("copy-ask").fetchSemanticsNodes().size)
        compose.onAllNodesWithTag("copy-ask")[0].performClick()
        until { copied != null }
        assertEquals("Refused ask", copied?.text)
        assertEquals(OutboxScope.Project("project/1"), copied?.scope)

        // Discard opens confirmation warning before removing.
        compose.onAllNodesWithTag("discard-ask")[0].performClick()
        compose.onNodeWithTag("discard-ask-confirm").assertIsDisplayed().performClick()
        until { coordinator.state.value.pending.size == 2 }
    }

    @Test fun offlineRestartRehydratesProjectFilterAndCachedHistory() {
        val storage = FakeStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage)
        val coordinator = PhoneOutboxCoordinator(outbox, scope)
        runBlocking {
            outbox.recordVerifiedSession(auth())
            outbox.cacheRounds(
                OutboxScope.Project("project/1"),
                listOf(CachedConversationRound("r1", 2_000L, "Offline question", "Offline reply")),
            )
            coordinator.refreshState()
        }

        val session = PhoneSession(mac, { throw PhoneSocketEnded(null) }, scope, "1.0.0")
        val prefs = context.getSharedPreferences("orbist-test-focus", Context.MODE_PRIVATE)
        prefs.edit().clear().commit()

        compose.setContent {
            PhoneLook {
                val outboxState = coordinator.state.value
                val focus = rememberProjectFocus(session, outboxState)
                FilterSheet(session, focus, frosted = false, fromKeys = false, onClose = {})
                ConversationSheet(
                    session = session,
                    focus = ProjectFocus(focus.board, focus.pills, "project/1", com.orbist.kit.PhoneProjectFocus.LetThrough(), {}, {}),
                    frosted = false,
                    onClose = {},
                    outbox = coordinator,
                )
            }
        }

        // Filter sheet rehydrates project/1 offline.
        compose.onNodeWithTag("filter-project/1").assertIsDisplayed()
        // Conversation sheet rehydrates cached text-only round offline.
        until { compose.onAllNodesWithTag("conversation-you").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("conversation-you").assertTextContains("Offline question")
        compose.onNodeWithTag("conversation-words").assertTextContains("Offline reply")
    }

    @Test
    @Config(qualifiers = "w640dp-h360dp-xxhdpi", fontScale = 1.35f)
    fun compactLandscapeWithRightNavigationInsetKeepsClearButtonOutsideNavBar() {
        val session = PhoneSession(mac, { throw PhoneSocketEnded(null) }, scope, "1.0.0")
        compose.setContent {
            PhoneLook {
                val focus = rememberProjectFocus(session)
                ConversationSheet(
                    session = session,
                    focus = focus,
                    frosted = false,
                    onClose = {},
                    imeUp = true,
                    horizontalInsets = WindowInsets(left = 60.dp, right = 48.dp),
                )
            }
        }
        compose.onNodeWithTag("conversation-search").performTextInput("nova")
        compose.waitForIdle()

        val clearBounds = compose.onNodeWithTag("conversation-clear-search").getBoundsInRoot()
        assertTrue(
            "Clear button right (${clearBounds.right}) must stay left of 48.dp nav bar on 640.dp viewport",
            clearBounds.right <= 640.dp - 48.dp,
        )
    }

    @Test
    fun refusedRemovedProjectShowsReasonAndNoRetry() {
        val storage = FakeStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage)
        val coordinator = PhoneOutboxCoordinator(outbox, scope)
        runBlocking {
            outbox.recordVerifiedSession(auth(projects = listOf(proj1, proj2)))
            outbox.enqueue("Moonrise orphan", OutboxScope.Project(proj1.id))
            val withoutProj1 = auth(projects = listOf(proj2))
            outbox.recordVerifiedSession(withoutProj1)
            outbox.beginNextSend(withoutProj1)
            coordinator.refreshState()
        }

        val session = PhoneSession(mac, { throw PhoneSocketEnded(null) }, scope, "1.0.0")
        compose.setContent {
            PhoneLook {
                val outboxState = coordinator.state.value
                val focus = rememberProjectFocus(session, outboxState)
                ConversationSheet(
                    session = session,
                    focus = focus,
                    frosted = false,
                    onClose = {},
                    outbox = coordinator,
                )
            }
        }

        compose.onNodeWithTag("pending-asks").assertIsDisplayed()
        compose.onNodeWithText("Moonrise orphan").assertIsDisplayed()
        compose.onNodeWithTag("pending-ask-reason").assertIsDisplayed()
        assertEquals(0, compose.onAllNodesWithTag("retry-ask").fetchSemanticsNodes().size)
        compose.onNodeWithTag("discard-ask").assertIsDisplayed()
    }

    @Test
    fun copyToDraftForRemovedProjectFallsBackToAllAndPreservesExistingDraftAndPhotos() {
        val store = MessageDraftStore()
        val homeKey = hostPin
        val allDraft = store.forScope(homeKey, null)
        allDraft.text.edit { append("Existing all text") }
        allDraft.photos.add(PhonePhoto.of(Bitmap.createBitmap(1, 1, Bitmap.Config.ARGB_8888)))
        val harborDraft = store.forScope(homeKey, proj2.id)
        harborDraft.text.edit { append("Harbor draft") }

        val target = applyRecoveredDraft(
            draftStore = store,
            homeKey = homeKey,
            availableProjectIds = setOf("global", proj2.id),
            recovered = RecoveredDraft("Moonrise orphan", OutboxScope.Project(proj1.id)),
        )

        assertEquals(null, target)
        assertEquals("Existing all text\nMoonrise orphan", allDraft.text.text.toString())
        assertEquals(1, allDraft.photos.size)
        assertEquals("Harbor draft", harborDraft.text.text.toString())

        // Repeated Copy tap does not append duplicate text.
        applyRecoveredDraft(
            draftStore = store,
            homeKey = homeKey,
            availableProjectIds = setOf("global", proj2.id),
            recovered = RecoveredDraft("Moonrise orphan", OutboxScope.Project(proj1.id)),
        )
        assertEquals("Existing all text\nMoonrise orphan", allDraft.text.text.toString())
    }

    @Test
    fun applyRecoveredDraftPreservesGlobalVsAllAndOfflineMissingBoard() {
        val store = MessageDraftStore()
        val homeKey = hostPin

        // Global stays "global" even if availableProjectIds doesn't list "global".
        val globalTarget = applyRecoveredDraft(
            draftStore = store,
            homeKey = homeKey,
            availableProjectIds = setOf(proj1.id),
            recovered = RecoveredDraft("Global ask", OutboxScope.Global),
        )
        assertEquals("global", globalTarget)
        assertEquals("Global ask", store.forScope(homeKey, "global").text.text.toString())
        assertEquals("", store.forScope(homeKey, null).text.text.toString())

        // Temporary missing board offline (null availableProjectIds) does not treat project as removed.
        val offlineTarget = applyRecoveredDraft(
            draftStore = store,
            homeKey = homeKey,
            availableProjectIds = null,
            recovered = RecoveredDraft("Project ask", OutboxScope.Project(proj1.id)),
        )
        assertEquals(proj1.id, offlineTarget)
        assertEquals("Project ask", store.forScope(homeKey, proj1.id).text.text.toString())
    }

    @Test
    fun pendingScopeCountAndConversationListAreScopedToProjectAndAllAggregates() {
        val storage = FakeStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage)
        val coordinator = PhoneOutboxCoordinator(outbox, scope)
        runBlocking {
            outbox.recordVerifiedSession(auth(projects = listOf(proj1, proj2)))
            outbox.enqueue("Moonrise ask", OutboxScope.Project(proj1.id))
            outbox.enqueue("Harbor ask", OutboxScope.Project(proj2.id))
            outbox.enqueue("Global ask", OutboxScope.Global)
            coordinator.refreshState()
        }
        val state = coordinator.state.value
        assertEquals(1, state.pendingCountFor(OutboxScope.Project(proj1.id)))
        assertEquals(1, state.pendingCountFor(OutboxScope.Project(proj2.id)))
        assertEquals(1, state.pendingCountFor(OutboxScope.Global))
        assertEquals(3, state.pendingCountFor(OutboxScope.All))

        val session = PhoneSession(mac, { throw PhoneSocketEnded(null) }, scope, "1.0.0")
        compose.setContent {
            PhoneLook {
                val baseFocus = rememberProjectFocus(session, state)
                ConversationSheet(
                    session = session,
                    focus = ProjectFocus(baseFocus.board, baseFocus.pills, proj1.id, com.orbist.kit.PhoneProjectFocus.LetThrough(), {}, {}),
                    frosted = false,
                    onClose = {},
                    outbox = coordinator,
                )
            }
        }

        compose.onNodeWithText("Moonrise ask").assertIsDisplayed()
        compose.onNodeWithText("Harbor ask").assertDoesNotExist()
        compose.onNodeWithText("Global ask").assertDoesNotExist()
    }

    @Test
    fun refusedItemNamesCopyDestinationAndRemovedProjectNamesAllProjectsAndGlobalWarning() {
        val storage = FakeStorage()
        val outbox = PhoneOutbox(hostPin, phonePin, storage)
        val coordinator = PhoneOutboxCoordinator(outbox, scope)
        runBlocking {
            outbox.recordVerifiedSession(auth(projects = listOf(proj1, proj2)))
            outbox.enqueue("Moonrise orphan", OutboxScope.Project(proj1.id))
            outbox.enqueue("Harbor expired", OutboxScope.Project(proj2.id))
            val withoutProj1 = auth(projects = listOf(proj2))
            outbox.recordVerifiedSession(withoutProj1)
            val d1 = outbox.beginNextSend(withoutProj1)
            if (d1 is com.orbist.kit.BeginSendResult.Ready) {
                outbox.finishDispatch(d1.dispatch.token, com.orbist.kit.DispatchOutcome.Refused(com.orbist.kit.OutboxRefusalReason.Expired))
            }
            coordinator.refreshState()
        }

        val session = PhoneSession(mac, { throw PhoneSocketEnded(null) }, scope, "1.0.0")
        compose.setContent {
            PhoneLook {
                val outboxState = coordinator.state.value
                val focus = rememberProjectFocus(session, outboxState)
                ConversationSheet(
                    session = session,
                    focus = focus,
                    frosted = false,
                    onClose = {},
                    outbox = coordinator,
                )
            }
        }

        compose.onNodeWithTag("pending-asks").assertIsDisplayed()
        compose.onAllNodesWithTag("pending-ask-reason")[0].assertTextContains("All projects draft", substring = true)
        compose.onAllNodesWithTag("pending-ask-reason")[0].assertTextContains("Global", substring = true)
        compose.onAllNodesWithTag("pending-ask-reason")[1].assertTextContains("${proj2.name} draft", substring = true)
    }
}
