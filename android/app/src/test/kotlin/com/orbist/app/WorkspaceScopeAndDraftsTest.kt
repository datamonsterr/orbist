package com.orbist.app

import android.app.Application
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.SoftwareKeyboardController
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotFocused
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.assertWidthIsAtLeast
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.pressKey
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.input.key.KeyEventType
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import com.orbist.kit.JoinedMac
import com.orbist.kit.PhoneContract
import com.orbist.kit.PhoneJson
import com.orbist.kit.PhoneReach
import com.orbist.kit.PhoneRequest
import com.orbist.kit.PhoneSession
import com.orbist.kit.PhoneWords
import com.orbist.kit.StandInComputer
import com.orbist.kit.get
import com.orbist.kit.list
import com.orbist.kit.text
import com.orbist.kit.whole
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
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
class WorkspaceScopeAndDraftsTest {
    @get:Rule val compose = createComposeRule()

    private val context: Application = ApplicationProvider.getApplicationContext()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val mac = JoinedMac(listOf("192.168.1.20:47623"), "a".repeat(43), "phone-1", "Studio")

    @Before fun words() { PhoneWords.source = ResourceWords(context.resources, context.packageName) }
    @After fun end() = scope.cancel()

    private fun until(condition: () -> Boolean) = compose.waitUntil(5_000) {
        ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS)
        condition()
    }

    private fun workspaceBoard(): JsonElement = PhoneJson.obj(
        "seq" to JsonPrimitive(1),
        "tasks" to JsonArray(emptyList()),
        "projects" to JsonArray(
            listOf(
                PhoneJson.obj("id" to JsonPrimitive("global"), "name" to JsonPrimitive("Global")),
                PhoneJson.obj("id" to JsonPrimitive("project/1"), "name" to JsonPrimitive("Observatory")),
                PhoneJson.obj("id" to JsonPrimitive("project/2"), "name" to JsonPrimitive("Beacon")),
            ),
        ),
    )

    private class FakeKeyboard : SoftwareKeyboardController {
        var hides = 0
        override fun show() {}
        override fun hide() { hides += 1 }
    }

    private fun startInReach(
        computer: StandInComputer,
        keyboard: SoftwareKeyboardController? = null,
    ): PhoneSession {
        val session = PhoneSession(mac, { computer }, scope, appVersion = "1.0.0", decoding = Dispatchers.Main)
        val home = PhoneHome(context, scope, "1.0.0")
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
        compose.setContent {
            val content = @androidx.compose.runtime.Composable {
                PhoneLook(dark = false) { HomeScreen(home, session) }
            }
            if (keyboard != null) {
                CompositionLocalProvider(LocalSoftwareKeyboardController provides keyboard) { content() }
            } else {
                content()
            }
        }
        compose.waitForIdle()
        return session
    }

    @Test fun openConversationIconReachableBeforeAnyTurnAndShowsScopeLine() {
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        startInReach(computer)

        compose.onNodeWithTag("open-conversation")
            .assertIsDisplayed()
            .assertWidthIsAtLeast(48.dp)
            .assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("settings-button").assertIsDisplayed()
        compose.onNodeWithTag("project-filter").assertIsDisplayed()
        compose.onNodeWithTag("scope-line").assertIsDisplayed().assertTextContains("Studio", substring = true)

        compose.onNodeWithTag("open-conversation").performClick()
        compose.onNodeWithTag("conversation-sheet").assertIsDisplayed()
    }

    @Test @Config(qualifiers = "w640dp-h360dp-xxhdpi")
    fun openConversationIconIsAtLeast48dpInCompactLandscape() {
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        startInReach(computer)

        compose.onNodeWithTag("open-conversation")
            .assertIsDisplayed()
            .assertWidthIsAtLeast(48.dp)
            .assertHeightIsAtLeast(48.dp)
    }

    @Test fun filterAcceptsEmptyCoordinatorProjectsAndIsolatesDraftsAndFailureRestore() {
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        startInReach(computer)

        // Type draft in All projects.
        compose.onNodeWithTag("message-input").performTextInput("draft all")
        compose.onNodeWithTag("message-input").assertTextEquals("draft all")

        // Switch to Observatory (empty coordinator project).
        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-project/1").assertIsDisplayed().performClick()
        compose.onNodeWithTag("message-input").assertTextEquals("")

        // Type in Observatory and send, then switch to Beacon before computer refuses.
        compose.onNodeWithTag("message-input").performTextInput("failing p1")
        compose.onNodeWithTag("send-button").performClick()
        compose.waitForIdle()

        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-project/2").performClick()
        compose.onNodeWithTag("message-input").assertTextEquals("")

        // Refuse the converse call from Observatory: must restore to project/1, NEVER Beacon!
        val converseInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`converse`.raw }
        assertEquals("project/1", converseInvoke["args"].list.first()["focusedProjectId"].text)
        computer.frame(
            "t" to "result",
            "id" to converseInvoke["id"].whole,
            "ok" to false,
            "error" to mapOf("message" to "Refused"),
        )
        compose.waitForIdle()
        compose.onNodeWithTag("message-input").assertTextEquals("")

        // Switch back to Observatory: restored draft is there.
        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-project/1").performClick()
        compose.onNodeWithTag("message-input").assertTextEquals("failing p1")

        // Switch back to All projects: original draft is still intact.
        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-all").performClick()
        compose.onNodeWithTag("message-input").assertTextEquals("draft all")
    }

    @Test fun successfulSendHidesImeAndClearsFocusWhenSameComposerAndNoNewText() {
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        val keyboard = FakeKeyboard()
        startInReach(computer, keyboard = keyboard)

        compose.onNodeWithTag("message-input").performTextInput("hello world")
        compose.onNodeWithTag("send-button").performClick()
        until { computer.invokes.any { it["channel"].text == PhoneRequest.`converse`.raw } }

        val converseInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`converse`.raw }
        computer.frame("t" to "result", "id" to converseInvoke["id"].whole, "ok" to true, "value" to mapOf("ok" to true))
        compose.waitForIdle()

        assertTrue("IME hide must be called after successful send", keyboard.hides > 0)
        compose.onNodeWithTag("message-input").assertIsNotFocused()
    }

    @Test fun sampleFocusIsMemoryOnlyDoesNotReadOrWritePreferences() {
        val saved = PreferencesSaved(context)
        saved.write("projectFocus.sample", "p-observatory")
        val session = PhoneSession.sample(scope)
        val home = PhoneHome(context, scope, "1.0.0")
        session.start()
        until { session.reach.value == PhoneReach.InReach }

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        // Sample must ignore stale preference and start on All projects.
        compose.onNodeWithTag("focus-row").assertDoesNotExist()

        // Picking Observatory in sample must NOT write to PreferencesSaved.
        saved.write("projectFocus.sample", null)
        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-p-observatory").performClick()
        compose.onNodeWithTag("focus-row").assertIsDisplayed()
        assertEquals(null, saved.read("projectFocus.sample"))
    }

    @Test fun editReplacementIdentityAndWordingPreservedOnFailure() {
        val lastTurn = PhoneJson.obj(
            "you" to JsonPrimitive("original words"),
            "askId" to JsonPrimitive("ask-1"),
            "sentAt" to JsonPrimitive(System.currentTimeMillis().toDouble()),
            "reply" to PhoneJson.obj("text" to JsonPrimitive("first reply"), "eligibility" to JsonPrimitive("completed")),
        )
        val computer = StandInComputer(
            mapOf(
                PhoneRequest.`board`.raw to workspaceBoard(),
                PhoneRequest.`lastTurn`.raw to lastTurn,
            ),
        )
        val session = PhoneSession(mac, { computer }, scope, appVersion = "1.0.0", decoding = Dispatchers.Main)
        val home = PhoneHome(context, scope, "1.0.0")
        session.start()
        until { computer.sent.isNotEmpty() }
        computer.welcome(
            seq = 0,
            catchUp = "reload",
            changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneSession.KEYED_ASKS_V1_CHANGE, PhoneContract.takeBackMessage),
            orbistPairingId = "pair-1",
        )
        until { computer.invokes.size >= 7 }
        computer.answer(cards = JsonArray(emptyList()))
        until { session.reach.value == PhoneReach.InReach }
        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        // Open take-back menu via long press on last-turn-you and choose Edit.
        compose.onNodeWithTag("last-turn-you", useUnmergedTree = true).performTouchInput { longClick() }
        compose.waitForIdle()
        compose.onNodeWithTag("last-turn-menu-edit").performClick()
        compose.onNodeWithTag("replacing-mark").assertIsDisplayed()
        compose.onNodeWithTag("message-input").performTextInput(" edited")
        compose.onNodeWithTag("send-button").performClick()
        until { computer.invokes.any { it["channel"].text == PhoneRequest.`converse`.raw } }

        val converseInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`converse`.raw }
        assertEquals("ask-1", converseInvoke["args"].list.first()["replaces"].text)
        computer.frame("t" to "result", "id" to converseInvoke["id"].whole, "ok" to false, "error" to mapOf("message" to "Refused"))
        compose.waitForIdle()

        // Both edited wording and replacement identity must be restored on failure.
        compose.onNodeWithTag("message-input").assertTextContains("original words", substring = true)
        compose.onNodeWithTag("replacing-mark").assertIsDisplayed()
    }

    @Test fun draftStoreOwnedPerSessionSurvivesSwitchingHomesAndClearsOnForget() {
        val macA = JoinedMac(listOf("192.168.1.20:47623"), "a".repeat(43), "phone-a", "Studio A")
        val macB = JoinedMac(listOf("192.168.1.21:47623"), "b".repeat(43), "phone-b", "Studio B")
        val computerA = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        val computerB = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        val sessionA = PhoneSession(macA, { computerA }, scope, appVersion = "1.0.0", decoding = Dispatchers.Main)
        val sessionB = PhoneSession(macB, { computerB }, scope, appVersion = "1.0.0", decoding = Dispatchers.Main)
        val home = PhoneHome(context, scope, "1.0.0")
        sessionA.start(); sessionB.start()
        until { computerA.sent.isNotEmpty() && computerB.sent.isNotEmpty() }
        computerA.welcome(0, "reload", changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE), orbistPairingId = "pair-a")
        computerB.welcome(0, "reload", changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE), orbistPairingId = "pair-b")
        until { computerA.invokes.size >= 7 && computerB.invokes.size >= 7 }
        computerA.answer(JsonArray(emptyList())); computerB.answer(JsonArray(emptyList()))
        until { sessionA.reach.value == PhoneReach.InReach && sessionB.reach.value == PhoneReach.InReach }

        var active by mutableStateOf(sessionA)
        compose.setContent {
            PhoneLook(dark = false) {
                key(active.mac.value.pin) {
                    HomeScreen(home, active)
                }
            }
        }
        compose.waitForIdle()

        compose.onNodeWithTag("message-input").performTextInput("draft on A")
        active = sessionB
        compose.waitForIdle()
        compose.onNodeWithTag("message-input").assertTextEquals("")
        active = sessionA
        compose.waitForIdle()
        compose.onNodeWithTag("message-input").assertTextEquals("draft on A")
    }

    @Test fun openConversationKeepsReasonableInputWidthAndScopeLineNotSub48dpClickable() {
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        startInReach(computer)

        compose.onNodeWithTag("message-input").assertWidthIsAtLeast(140.dp)
        val scopeNode = compose.onNodeWithTag("scope-line").fetchSemanticsNode()
        val isClickable = SemanticsActions.OnClick in scopeNode.config
        if (isClickable) {
            compose.onNodeWithTag("scope-line").assertHeightIsAtLeast(48.dp)
        }
    }
}
