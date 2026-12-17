package com.orbist.app

import android.app.Application
import androidx.compose.runtime.getValue
import androidx.compose.runtime.setValue
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.assertWidthIsAtLeast
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.pressKey
import androidx.compose.ui.unit.dp
import androidx.test.core.app.ApplicationProvider
import com.orbist.kit.JoinedMac
import com.orbist.kit.PhoneJson
import com.orbist.kit.PhoneKeptMacs
import com.orbist.kit.PhoneReach
import com.orbist.kit.PhoneRequest
import com.orbist.kit.PhoneSession
import com.orbist.kit.PhoneWords
import com.orbist.kit.StandInComputer
import com.orbist.kit.get
import com.orbist.kit.text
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
import java.io.File
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(application = Application::class, sdk = [35], qualifiers = "w360dp-h720dp-xxhdpi")
class HomeFilterTest {
    @get:Rule val compose = createComposeRule()

    private val context: Application = ApplicationProvider.getApplicationContext()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val macA = JoinedMac(listOf("192.168.1.20:47623"), "a".repeat(43), "phone-a", "Studio")
    private val macB = JoinedMac(listOf("10.0.0.4:47623"), "b".repeat(43), "phone-b", "Beacon")
    private val macC = JoinedMac(listOf("172.16.3.9:47623"), "c".repeat(43), "phone-c", "Observatory")

    @Before fun setup() {
        PhoneWords.source = ResourceWords(context.resources, context.packageName)
        File(context.noBackupFilesDir, "kept.json").delete()
        File(context.noBackupFilesDir, "kept.json.new").deleteRecursively()
        File(context.noBackupFilesDir, "joined.json").delete()
    }

    @After fun teardown() {
        scope.cancel()
        File(context.noBackupFilesDir, "kept.json").delete()
        File(context.noBackupFilesDir, "kept.json.new").deleteRecursively()
        File(context.noBackupFilesDir, "joined.json").delete()
    }

    private fun until(condition: () -> Boolean) = compose.waitUntil(5_000) {
        ShadowLooper.idleMainLooper(50, TimeUnit.MILLISECONDS)
        condition()
    }

    private fun workspaceBoard(projects: List<Pair<String, String>> = listOf("global" to "Global", "project/1" to "Moonrise", "project/2" to "Star chart")): JsonElement =
        PhoneJson.obj(
            "seq" to JsonPrimitive(1),
            "tasks" to JsonArray(emptyList()),
            "projects" to JsonArray(projects.map { (id, name) -> PhoneJson.obj("id" to JsonPrimitive(id), "name" to JsonPrimitive(name)) }),
        )

    private fun startInReach(
        mac: JoinedMac,
        computer: StandInComputer,
        changes: List<String> = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneSession.KEYED_ASKS_V1_CHANGE),
        access: String = "full",
    ): PhoneSession {
        val session = PhoneSession(mac, { computer }, scope, appVersion = "1.0.0", decoding = Dispatchers.Main)
        session.start()
        until { computer.sent.isNotEmpty() }
        computer.welcome(
            seq = 0,
            catchUp = "reload",
            access = access,
            changes = changes,
            orbistPairingId = "pair-${mac.name}",
        )
        until { computer.invokes.size >= 7 }
        computer.answer(cards = JsonArray(emptyList()))
        until { session.reach.value == PhoneReach.InReach }
        return session
    }

    @Test fun singleLegacyHostWithNoProjectChoiceHidesFilterButton() {
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard(listOf("global" to "Global"))))
        val session = startInReach(macA, computer, changes = emptyList())
        val home = PhoneHome(context, scope, "1.0.0")

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        compose.onNodeWithTag("project-filter").assertDoesNotExist()
    }

    @Test fun singleHostWithProjectsShowsPairedHomeAndCapabilitiesAndGlobalHint() {
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        val session = startInReach(macA, computer)
        val home = PhoneHome(context, scope, "1.0.0")

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-sheet").assertIsDisplayed()
        compose.onNodeWithTag("filter-all")
            .assertIsDisplayed()
            .assertHeightIsAtLeast(48.dp)
            .assertTextContains("Global", substring = true)
        compose.onNodeWithTag("filter-home-current")
            .assertIsDisplayed()
            .assertHeightIsAtLeast(48.dp)
            .assertTextContains("Studio", substring = true)
            .assertTextContains("Connected", substring = true)
            .assertTextContains("queued asks", substring = true, ignoreCase = true)
    }

    @Test fun legacyHostOmitsGlobalHintAndQueuedCapability() {
        val computer = StandInComputer(
            mapOf(
                PhoneRequest.`board`.raw to PhoneJson.obj(
                    "seq" to JsonPrimitive(1),
                    "tasks" to JsonArray(emptyList()),
                    "projects" to JsonArray(
                        listOf(
                            PhoneJson.obj("id" to JsonPrimitive("p1"), "name" to JsonPrimitive("Alpha"), "repo" to PhoneJson.obj("name" to JsonPrimitive("alpha"))),
                            PhoneJson.obj("id" to JsonPrimitive("p2"), "name" to JsonPrimitive("Beta"), "repo" to PhoneJson.obj("name" to JsonPrimitive("beta"))),
                        ),
                    ),
                ),
            ),
        )
        val session = startInReach(macA, computer, changes = emptyList())
        val home = PhoneHome(context, scope, "1.0.0")

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        compose.onNodeWithTag("project-filter").performClick()
        val allNode = compose.onNodeWithTag("filter-all").fetchSemanticsNode()
        val allText = allNode.config[androidx.compose.ui.semantics.SemanticsProperties.Text].joinToString(" ") { it.text }
        assertTrue("Legacy host must not claim asks go to Global: $allText", !allText.contains("Global", ignoreCase = true))

        val homeNode = compose.onNodeWithTag("filter-home-current").fetchSemanticsNode()
        val homeText = homeNode.config[androidx.compose.ui.semantics.SemanticsProperties.Text].joinToString(" ") { it.text }
        assertTrue("Legacy host must not claim queued asks supported: $homeText", !homeText.contains("Tasks and queued asks", ignoreCase = true))
    }

    @Test fun multipleKeptHomesOfferedEvenWithoutProjectChoiceAndSwitchCallsShow() {
        JoinedStore(context.noBackupFilesDir).write(PhoneKeptMacs(macA, listOf(macB, macC)))
        val home = PhoneHome(context, scope, "1.0.0")
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard(listOf("global" to "Global"))))
        val session = startInReach(macA, computer)

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        compose.onNodeWithTag("project-filter").assertIsDisplayed().performClick()
        compose.onNodeWithTag("filter-sheet").assertIsDisplayed()
        compose.onNodeWithTag("filter-all").assertDoesNotExist()
        compose.onNodeWithTag("filter-home-current")
            .assertIsDisplayed()
            .assertTextContains("Studio", substring = true)
        compose.onNodeWithTag("filter-home-other-0")
            .assertIsDisplayed()
            .assertHeightIsAtLeast(48.dp)
            .assertTextContains("Beacon", substring = true)
        compose.onNodeWithTag("filter-home-other-1")
            .assertIsDisplayed()
            .assertHeightIsAtLeast(48.dp)
            .assertTextContains("Observatory", substring = true)

        // No addresses or pins leaked in home rows.
        val otherText = compose.onNodeWithTag("filter-home-other-0").fetchSemanticsNode()
            .config[androidx.compose.ui.semantics.SemanticsProperties.Text].joinToString(" ") { it.text }
        assertTrue("Address must not appear in home row: $otherText", !otherText.contains("10.0.0.4"))
        assertTrue("Pin must not appear in home row: $otherText", !otherText.contains(macB.pin))

        // Picking another home dismisses sheet and calls home.show(macB.pin).
        compose.onNodeWithTag("filter-home-other-0").performClick()
        compose.waitForIdle()
        compose.onNodeWithTag("filter-sheet").assertDoesNotExist()
        assertEquals(macB.pin, home.kept.value.shown?.pin)
    }

    @Test fun failedHomeSwitchKeepsPreviousHomeVisible() {
        JoinedStore(context.noBackupFilesDir).write(PhoneKeptMacs(macA, listOf(macB)))
        val home = PhoneHome(context, scope, "1.0.0")
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        val session = startInReach(macA, computer)

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        // Cause store.write to fail by making kept.json.new a non-empty directory.
        val blocker = File(context.noBackupFilesDir, "kept.json.new")
        blocker.mkdirs()
        File(blocker, "lock").writeText("locked")

        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-home-other-0").performClick()
        compose.waitForIdle()

        compose.onNodeWithTag("filter-sheet").assertDoesNotExist()
        assertEquals(macA.pin, home.kept.value.shown?.pin)
        compose.onNodeWithTag("scope-line").assertTextContains("Studio", substring = true)
    }

    @Test fun sampleNeverOffersRealKeptHomes() {
        JoinedStore(context.noBackupFilesDir).write(PhoneKeptMacs(macA, listOf(macB)))
        val home = PhoneHome(context, scope, "1.0.0")
        val session = PhoneSession.sample(scope)
        session.start()
        until { session.reach.value == PhoneReach.InReach }

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-sheet").assertIsDisplayed()
        compose.onNodeWithTag("filter-all").assertIsDisplayed()
        compose.onNodeWithTag("filter-home-current").assertDoesNotExist()
        compose.onNodeWithTag("filter-home-other-0").assertDoesNotExist()
        compose.onNodeWithText("Studio").assertDoesNotExist()
        compose.onNodeWithText("Beacon").assertDoesNotExist()
    }

    @Test fun focusClearTargetIsAtLeast48dp() {
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        val session = startInReach(macA, computer)
        val home = PhoneHome(context, scope, "1.0.0")

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-project/1").performClick()
        compose.waitForIdle()

        compose.onNodeWithTag("focus-clear")
            .assertIsDisplayed()
            .assertWidthIsAtLeast(48.dp)
            .assertHeightIsAtLeast(48.dp)
    }

    @Test fun keyboardFocusesCheckedProjectWhenPresentAndCurrentHomeWhenNoProjects() {
        JoinedStore(context.noBackupFilesDir).write(PhoneKeptMacs(macA, listOf(macB)))
        val home = PhoneHome(context, scope, "1.0.0")
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard(listOf("global" to "Global"))))
        val session = startInReach(macA, computer)

        compose.setContent {
            PhoneLook(dark = false) {
                val focus = rememberProjectFocus(session)
                FilterSheet(session, focus, frosted = false, fromKeys = true, home = home, onClose = {})
            }
        }
        compose.waitForIdle()

        compose.onNodeWithTag("filter-home-current").assertIsFocused()
    }

    @Test fun switchingHomeDoesNotReusePreviousHomesProjectOrDraft() {
        JoinedStore(context.noBackupFilesDir).write(PhoneKeptMacs(macA, listOf(macB)))
        val home = PhoneHome(context, scope, "1.0.0")
        val computerA = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        val sessionA = startInReach(macA, computerA)
        val computerB = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        val sessionB = startInReach(macB, computerB)

        var active by androidx.compose.runtime.mutableStateOf(sessionA)
        compose.setContent {
            PhoneLook(dark = false) {
                androidx.compose.runtime.key(active.mac.value.pin) {
                    HomeScreen(home, active)
                }
            }
        }
        compose.waitForIdle()

        // Focus project/1 and type draft on Home A.
        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-project/1").performClick()
        compose.onNodeWithTag("focus-row").assertIsDisplayed()
        compose.onNodeWithTag("message-input").performTextInput("draft on Northstar")

        // Switch to Home B via Filter.
        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-home-other-0").performClick()
        compose.waitForIdle()
        assertEquals(macB.pin, home.kept.value.shown?.pin)

        active = sessionB
        compose.waitForIdle()

        // Home B starts on All projects with empty draft, no automatic submits.
        compose.onNodeWithTag("focus-row").assertDoesNotExist()
        compose.onNodeWithTag("message-input").assertTextContains("")
        assertTrue(
            "Switching home must not auto-submit asks",
            computerB.invokes.none { it["channel"].text == PhoneRequest.`converse`.raw },
        )
    }

    @Test
    @Config(qualifiers = "w640dp-h360dp-xxhdpi", fontScale = 1.35f)
    fun landscapeLargeFontTwoColumnsAndScrollable() {
        JoinedStore(context.noBackupFilesDir).write(PhoneKeptMacs(macA, listOf(macB, macC)))
        val home = PhoneHome(context, scope, "1.0.0")
        val computer = StandInComputer(mapOf(PhoneRequest.`board`.raw to workspaceBoard()))
        val session = startInReach(macA, computer)

        compose.setContent { PhoneLook(dark = false) { HomeScreen(home, session) } }
        compose.waitForIdle()

        compose.onNodeWithTag("project-filter").performClick()
        compose.onNodeWithTag("filter-sheet").assertIsDisplayed()
        compose.onNodeWithTag("filter-home-other-1").performScrollTo().assertIsDisplayed()
        val projectBounds = compose.onNodeWithTag("filter-all").fetchSemanticsNode().boundsInRoot
        val homeBounds = compose.onNodeWithTag("filter-home-current").fetchSemanticsNode().boundsInRoot
        assertTrue(
            "In 640dp landscape, Paired home column should sit beside Project column (home.left=${homeBounds.left}, project.right=${projectBounds.right})",
            homeBounds.left >= projectBounds.right - 1f,
        )
    }
}
