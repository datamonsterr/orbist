package com.orbist.app

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.assertWidthIsAtLeast
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.junit4.StateRestorationTester
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.pressKey
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import com.orbist.kit.JoinedMac
import com.orbist.kit.PhoneJson
import com.orbist.kit.PhoneReach
import com.orbist.kit.PhoneRequest
import com.orbist.kit.PhoneSession
import com.orbist.kit.PhoneWords
import com.orbist.kit.StandInComputer
import com.orbist.kit.get
import com.orbist.kit.list
import com.orbist.kit.numeric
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
class ConversationSheetSearchAndCacheTest {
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

    private fun page(rounds: List<JsonElement>, more: Boolean): JsonElement = PhoneJson.obj(
        "rounds" to JsonArray(rounds),
        "more" to JsonPrimitive(more),
    )

    private fun round(id: String, at: Long, you: String, reply: String): JsonElement = PhoneJson.obj(
        "id" to JsonPrimitive(id),
        "at" to JsonPrimitive(at),
        "kind" to JsonPrimitive("message"),
        "you" to JsonPrimitive(you),
        "reply" to PhoneJson.obj("text" to JsonPrimitive(reply), "eligibility" to JsonPrimitive("completed")),
    )

    @Test fun searchClearNoMatchesAndManualLoadEarlierWorkAndCacheAcrossReopenAndOffline() {
        val page1 = page(
            listOf(
                round("r-2", 2_000L, "Use the sunflowers for header", "Updated hero with sunflowers"),
                round("r-1", 1_000L, "Check contrast tokens", "Contrast audit passed"),
            ),
            more = true,
        )
        val page2 = page(
            listOf(
                round("r-0", 500L, "Earlier migration-key note", "Saved migration-key"),
            ),
            more = false,
        )
        val computer = StandInComputer()
        val session = PhoneSession(mac, { computer }, scope, appVersion = "1.0.0", decoding = Dispatchers.Main)
        val home = PhoneHome(context, scope, "1.0.0")
        session.start()
        until { computer.sent.isNotEmpty() }
        computer.welcome(0, "reload", changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE), orbistPairingId = "pair-1")
        until { computer.invokes.size >= 7 }
        computer.answer(cards = JsonArray(emptyList()))
        until { session.reach.value == PhoneReach.InReach }

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        // Open Conversation and answer page 1.
        compose.onNodeWithTag("open-conversation").performClick()
        until { computer.invokes.any { it["channel"].text == PhoneRequest.`conversation`.raw } }
        val firstConv = computer.invokes.last { it["channel"].text == PhoneRequest.`conversation`.raw }
        computer.frame("t" to "result", "id" to firstConv["id"].whole, "ok" to true, "value" to page1)
        compose.waitForIdle()

        // Search matching round.
        compose.onNodeWithTag("conversation-search").performTextInput("sunflowers")
        compose.onNodeWithText("1 matching round in 2 loaded rounds").assertIsDisplayed()
        compose.onNodeWithTag("conversation-round-r-2").assertIsDisplayed()
        compose.onNodeWithTag("conversation-round-r-1").assertDoesNotExist()

        // Clear search restores all loaded rounds.
        compose.onNodeWithTag("conversation-clear-search").performClick()
        compose.onNodeWithTag("conversation-round-r-1").assertIsDisplayed()
        compose.onNodeWithTag("conversation-round-r-2").assertIsDisplayed()

        // Zero matches still offers manual Load earlier.
        compose.onNodeWithTag("conversation-search").performTextInput("migration-key")
        compose.onNodeWithTag("conversation-no-matches").assertIsDisplayed()
        compose.onNodeWithTag("conversation-load-earlier").assertIsDisplayed().performClick()

        val secondConv = computer.invokes.last { it["channel"].text == PhoneRequest.`conversation`.raw }
        assertEquals(1_000.0, secondConv["args"].list.first()["before"]["at"].toString().toDouble(), 0.01)
        computer.frame("t" to "result", "id" to secondConv["id"].whole, "ok" to true, "value" to page2)
        compose.waitForIdle()

        // Now match appears from newly loaded earlier page!
        compose.onNodeWithTag("conversation-round-r-0").assertIsDisplayed()
        compose.onNodeWithText("1 matching round in 3 loaded rounds").assertIsDisplayed()

        // Close sheet, go offline, reopen sheet: cached history is still visible!
        compose.onNodeWithTag("conversation-sheet").performKeyInput { pressKey(Key.Escape) }
        compose.waitForIdle()
        computer.cancel(1001)
        ShadowLooper.idleMainLooper(PhoneSession.PATIENCE_MS + 1_000, TimeUnit.MILLISECONDS)
        compose.onNodeWithTag("open-conversation").performClick()
        compose.onNodeWithTag("conversation-round-r-2").assertIsDisplayed()
        compose.onNodeWithTag("conversation-scroll").performScrollToNode(hasTestTag("conversation-round-r-0"))
        compose.onNodeWithTag("conversation-round-r-0").assertIsDisplayed()
    }

    @Test fun searchInputIsAtLeast48dp() {
        val computer = StandInComputer()
        val session = PhoneSession(mac, { computer }, scope, appVersion = "1.0.0", decoding = Dispatchers.Main)
        val home = PhoneHome(context, scope, "1.0.0")
        session.start()
        until { computer.sent.isNotEmpty() }
        computer.welcome(0, "reload", changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE), orbistPairingId = "pair-1")
        until { computer.invokes.size >= 7 }
        computer.answer(cards = JsonArray(emptyList()))
        until { session.reach.value == PhoneReach.InReach }

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.onNodeWithTag("open-conversation").performClick()
        compose.onNodeWithTag("conversation-search").assertHeightIsAtLeast(48.dp)
    }

    @Test @Config(qualifiers = "w640dp-h360dp-xxhdpi", fontScale = 1.35f)
    fun compactLandscapeSearchWithImeOmitsChromeAndKeepsSearchClearAndResultVisible() {
        val computer = StandInComputer()
        val session = PhoneSession(mac, { computer }, scope, appVersion = "1.0.0", decoding = Dispatchers.Main)
        session.start()
        until { computer.sent.isNotEmpty() }
        computer.welcome(0, "reload", changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE), orbistPairingId = "pair-1")
        until { computer.invokes.size >= 7 }
        computer.answer(cards = JsonArray(emptyList()))
        until { session.reach.value == PhoneReach.InReach }

        var imeUp by mutableStateOf(true)
        compose.setContent {
            PhoneLook(dark = false) {
                val focus = rememberProjectFocus(session)
                ConversationSheet(session, focus, frosted = false, onClose = {}, imeUp = imeUp)
            }
        }
        until { computer.invokes.any { it["channel"].text == PhoneRequest.`conversation`.raw } }
        val conv = computer.invokes.last { it["channel"].text == PhoneRequest.`conversation`.raw }
        computer.frame("t" to "result", "id" to conv["id"].whole, "ok" to true, "value" to page(emptyList(), more = false))
        compose.waitForIdle()

        compose.onNodeWithTag("conversation-search").performTextInput("nova")
        compose.waitForIdle()

        // Chrome (Everything/Cards segmented buttons) hidden while compact IME search is active.
        compose.onNodeWithTag("conversation-show").assertDoesNotExist()
        compose.onNodeWithTag("conversation-search").assertIsDisplayed().assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("conversation-clear-search")
            .assertIsDisplayed()
            .assertWidthIsAtLeast(48.dp)
            .assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("conversation-no-matches").assertIsDisplayed()

        // Chrome returns when IME hides.
        imeUp = false
        compose.waitForIdle()
        compose.onNodeWithTag("conversation-show").assertIsDisplayed()
    }

    @Test fun searchQueryPreservedAcrossRotation() {
        val computer = StandInComputer()
        val session = PhoneSession(mac, { computer }, scope, appVersion = "1.0.0", decoding = Dispatchers.Main)
        val home = PhoneHome(context, scope, "1.0.0")
        session.start()
        until { computer.sent.isNotEmpty() }
        computer.welcome(0, "reload", changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE), orbistPairingId = "pair-1")
        until { computer.invokes.size >= 7 }
        computer.answer(cards = JsonArray(emptyList()))
        until { session.reach.value == PhoneReach.InReach }

        val restoration = StateRestorationTester(compose)
        restoration.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.onNodeWithTag("open-conversation").performClick()
        compose.onNodeWithTag("conversation-search").performTextInput("sunflowers")
        compose.waitForIdle()

        restoration.emulateSavedInstanceStateRestore()
        compose.waitForIdle()
        compose.onNodeWithTag("conversation-search").assertTextContains("sunflowers")
    }
}
