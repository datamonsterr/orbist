package com.orbist.app

import android.app.Application
import android.view.View
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.input.key.Key
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.test.assertHeightIsAtLeast
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsFocused
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertTextEquals
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onAllNodesWithText
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performKeyInput
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.pressKey
import androidx.compose.ui.test.withKeyDown
import androidx.compose.ui.unit.dp
import androidx.core.graphics.Insets
import androidx.core.view.ViewCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.core.app.ApplicationProvider
import com.orbist.kit.JoinedMac
import com.orbist.kit.PhoneReach
import com.orbist.kit.PhoneRequest
import com.orbist.kit.PhoneSession
import com.orbist.kit.PhoneWords
import com.orbist.kit.StandInComputer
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
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.shadows.ShadowLooper
import java.util.concurrent.TimeUnit

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35], qualifiers = "w411dp-h891dp-xxhdpi")
class CoordinatorTasksTest {
    @get:Rule val compose = createComposeRule()

    private val context: Application = ApplicationProvider.getApplicationContext()
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main)
    private val mac = JoinedMac(listOf("192.168.1.20:47623"), "a".repeat(43), "phone-1", "Northstar")

    @Before fun words() { PhoneWords.source = ResourceWords(context.resources, context.packageName) }
    @After fun end() = scope.cancel()

    private fun until(condition: () -> Boolean) = compose.waitUntil(10_000) {
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
        condition()
    }

    private fun taskJson(
        id: String = "t1",
        status: String = "active",
        activity: String? = "running",
        startedAt: Long? = 1_700_000_000_000L,
        waitingCardId: String? = null,
        continueOk: Boolean = false,
        note: String = "",
    ): Map<String, Any?> {
        val map = mutableMapOf<String, Any?>(
            "id" to id,
            "key" to "p1-$id",
            "projectId" to "project/1",
            "kind" to "work",
            "title" to "Garden club hero photo",
            "goal" to "Garden club hero photo",
            "status" to status,
            "createdAt" to 1_700_000_000_000L,
            "blockedBy" to emptyList<String>(),
            "moves" to mapOf("start-task" to mapOf("ok" to false), "continue-task" to mapOf("ok" to continueOk)),
            "flags" to mapOf("blocked" to (waitingCardId != null), "held" to false, "needsYou" to (waitingCardId != null), "ready" to continueOk),
        )
        if (startedAt != null) map["startedAt"] = startedAt
        if (activity != null) map["activity"] = activity
        if (waitingCardId != null) map["waitingCardId"] = waitingCardId
        if (status == "active" && activity == "interrupted" && note.isNotEmpty()) map["problem"] = note
        if (status == "done" && note.isNotEmpty()) map["outcomeSummary"] = note
        return map
    }

    private fun boardJson(tasks: List<Map<String, Any?>>): JsonElement = StandInComputer.json(mapOf(
        "seq" to 0,
        "tasks" to tasks,
        "projects" to listOf(mapOf("id" to "project/1", "key" to "p1", "name" to "Moonrise", "repo" to mapOf("name" to "Moonrise"))),
        "links" to emptyList<Any>(),
        "moves" to emptyMap<String, Any>(),
    ))

    private fun startCoordinator(
        served: MutableMap<String, JsonElement>,
        access: String = "full",
        onHostView: (View) -> Unit = {},
    ): Pair<StandInComputer, PhoneSession> {
        val computer = StandInComputer(served)
        val session = PhoneSession(mac, { computer }, scope, "1.0.0", decoding = Dispatchers.Default)
        val content = @Composable {
            onHostView(LocalView.current)
            PhoneLook(dark = false) {
                PhoneWorkspace(PhoneHome(context, scope, "1.0.0"), session, null)
            }
        }
        compose.setContent(content)
        session.start()
        until { computer.sent.isNotEmpty() }
        computer.welcome(seq = 0, catchUp = "reload", access = access, changes = listOf("orbist-workspace-v1", "orbist-keyed-asks-v1"), orbistPairingId = "pair-1")
        until { computer.answer(StandInComputer.json(emptyList<Any>())); session.reach.value == PhoneReach.InReach }
        return computer to session
    }

    @Test fun coordinatorCrewmateSteerIsTextOnlyAndContinueShowsAfterStop() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val failed = taskJson(id = "t1", status = "active", activity = "interrupted", continueOk = true)
        val crew = StandInComputer.json(mapOf(
            "taskId" to "t1", "earlier" to 0, "revision" to "t1:1",
            "lines" to listOf(mapOf("id" to "brief", "kind" to "brief", "text" to "Garden club hero photo")),
        ))
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(working)),
            PhoneRequest.`detail`.raw to StandInComputer.json(working),
            PhoneRequest.`crew`.raw to crew,
            PhoneRequest.`live`.raw to StandInComputer.json(mapOf("text" to "", "since" to 1_700_000_000_000L)),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("steer-box").fetchSemanticsNodes().isNotEmpty() }

        // Text-only steer: no photo picker on coordinator.
        compose.onAllNodesWithTag("steer-photos").fetchSemanticsNodes().let { assertEquals(0, it.size) }

        compose.onNodeWithTag("steer-box").performTextInput("  Keep caption short  ")
        compose.onNodeWithTag("steer-task").assertIsEnabled().performClick()
        until { computer.answer(); computer.invokes.any { it["channel"].text == PhoneRequest.`steer`.raw } }
        val steerReq = computer.invokes.last { it["channel"].text == PhoneRequest.`steer`.raw }["args"].toString()
        assertFalse("steer must not include images", steerReq.contains("images"))
        assertTrue("steer must be trimmed", steerReq.contains("\"Keep caption short\""))

        // Stop uses inf:task:interrupt, never stop-task.
        until { computer.answer(); runCatching { compose.onNodeWithTag("crew-stop").assertIsEnabled() }.isSuccess }
        compose.onNodeWithTag("crew-stop").performClick()
        until { computer.answer(); computer.invokes.any { it["channel"].text == PhoneRequest.`interrupt`.raw } }
        assertFalse(computer.invokes.any { it["args"].toString().contains("\"stop-task\"") })

        // Transition to Failed: Steer disabled with reason, Continue visible on Crewmate tab.
        served[PhoneRequest.`board`.raw] = boardJson(listOf(failed))
        served[PhoneRequest.`detail`.raw] = StandInComputer.json(failed)
        served[PhoneRequest.`live`.raw] = StandInComputer.json(mapOf("text" to "", "since" to null))
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:tasks", "payload" to boardJson(listOf(failed)))
        until { computer.answer(); runCatching { compose.onNodeWithTag("continue-task").assertIsEnabled() }.isSuccess }
        compose.onNodeWithTag("steer-task").assertIsNotEnabled()
        compose.onNodeWithTag("continue-task").assertIsEnabled()
        compose.onNodeWithTag("continue-task").performClick()
        until { computer.answer(); computer.invokes.any { it["channel"].text == PhoneRequest.`run`.raw && it["args"].toString().contains("\"continue-task\"") } }
    }

    @Test fun coordinatorInfoTabDisablesDropWithReason() {
        val failed = taskJson(id = "t1", status = "active", activity = "interrupted", continueOk = true, note = "Paused")
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(failed)),
            PhoneRequest.`detail`.raw to StandInComputer.json(failed),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("drop-task").fetchSemanticsNodes().isNotEmpty() }

        compose.onNodeWithTag("drop-task").assertIsNotEnabled()
        compose.onNodeWithText(context.getString(R.string.task_control_drop_unsupported)).assertIsDisplayed()
        compose.onNodeWithTag("continue-task").assertIsEnabled()
    }

    @Test fun coordinatorLongPressDisablesPinAndDropWithReason() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val served = mutableMapOf(PhoneRequest.`board`.raw to boardJson(listOf(working)))
        startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performTouchInput { longClick() }
        compose.onNodeWithTag("row-move-pin").assertIsNotEnabled()
        compose.onNodeWithTag("row-move-drop").assertIsNotEnabled()
        compose.onAllNodesWithText(context.getString(R.string.task_control_action_unsupported))[0].assertIsDisplayed()
    }

    @Test fun coordinatorAskingShowCardUsesLocalCardAndDisablesMissingCard() {
        val asking = taskJson(id = "t1", status = "active", activity = "idle", waitingCardId = "c1")
        val card = mapOf("id" to "c1", "taskId" to "t1", "author" to "firstmate", "title" to "Question", "body" to "<p>Pick one</p>", "createdAt" to 0, "actions" to emptyList<Any>())
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(asking)),
            PhoneRequest.`detail`.raw to StandInComputer.json(asking),
            "inf:cards:list" to StandInComputer.json(emptyList<Any>()),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("show-card").fetchSemanticsNodes().isNotEmpty() }
        // Card c1 is not in liveCards -> show-card is disabled with unavailable reason.
        compose.onNodeWithTag("show-card").assertIsNotEnabled()
        compose.onNodeWithTag("card-unavailable-reason").assertIsDisplayed()

        // Push card c1 -> show-card becomes enabled and opens c1 without inf:task:run show-card.
        served["inf:cards:list"] = StandInComputer.json(listOf(card))
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:cards", "payload" to StandInComputer.json(listOf(card)))
        until { computer.answer(); compose.onAllNodesWithTag("card-unavailable-reason").fetchSemanticsNodes().isEmpty() }
        compose.onNodeWithTag("show-card").assertIsEnabled().performClick()
        assertFalse(computer.invokes.any { it["args"].toString().contains("\"show-card\"") })
    }

    @Test fun coordinatorRemovedTaskDisablesStaleControls() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(working)),
            PhoneRequest.`detail`.raw to StandInComputer.json(working),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("crew-stop").fetchSemanticsNodes().isNotEmpty() && computer.invokes.any { it["channel"].text == PhoneRequest.`detail`.raw } }
        computer.answer()
        compose.waitForIdle()

        // Remove task from coordinator: detail fails and board no longer lists t1.
        served[PhoneRequest.`board`.raw] = boardJson(emptyList())
        served.remove(PhoneRequest.`detail`.raw)
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:tasks", "payload" to boardJson(emptyList()))
        until {
            computer.answer()
            compose.onAllNodesWithTag("task-removed").fetchSemanticsNodes().isNotEmpty()
        }
        compose.onNodeWithTag("crew-stop").assertIsNotEnabled()
        compose.onNodeWithTag("steer-task").assertIsNotEnabled()
    }

    @Test @Config(qualifiers = "w640dp-h360dp-land-xxhdpi", fontScale = 1.35f)
    fun coordinatorCompactLandscapeAndLargeTextKeepControlsReachable() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(working)),
            PhoneRequest.`detail`.raw to StandInComputer.json(working),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performScrollTo().assertIsDisplayed().performClick()
        until { computer.answer(); compose.onAllNodesWithTag("steer-box").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("steer-box").assertIsDisplayed()
        compose.onNodeWithTag("steer-task").assertIsDisplayed()
        compose.onNodeWithTag("crew-stop").assertIsDisplayed()
        compose.onNodeWithTag("record-tab-info").assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("record-tab-crewmate").assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("record-back").assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("steer-task").assertHeightIsAtLeast(48.dp)
    }

    @Test @Config(qualifiers = "w640dp-h360dp-land-xxhdpi", fontScale = 1.35f)
    fun coordinatorCompactLandscapeAndImeRoom130dpKeepControlsReachable() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(working)),
            PhoneRequest.`detail`.raw to StandInComputer.json(working),
        )
        val computer = StandInComputer(served)
        val session = PhoneSession(mac, { computer }, scope, "1.0.0", decoding = Dispatchers.Default)
        var imeUp by mutableStateOf(false)
        compose.setContent {
            PhoneLook(dark = false) {
                Box(if (imeUp) Modifier.height(130.dp) else Modifier) {
                    TaskRecord(session, "t1", rememberProjectFocus(session), onClose = {}, shows = {})
                }
            }
        }
        session.start()
        until { computer.sent.isNotEmpty() }
        computer.welcome(seq = 0, catchUp = "reload", changes = listOf("orbist-workspace-v1", "orbist-keyed-asks-v1"), orbistPairingId = "pair-1")
        until {
            computer.answer(StandInComputer.json(emptyList<Any>()))
            session.reach.value == PhoneReach.InReach &&
                compose.onAllNodesWithTag("record-tab-crewmate").fetchSemanticsNodes().isNotEmpty()
        }

        compose.onNodeWithTag("record-tab-crewmate").assertIsDisplayed().performClick()
        until { computer.answer(); compose.onAllNodesWithTag("steer-box").fetchSemanticsNodes().isNotEmpty() }
        imeUp = true
        compose.waitForIdle()
        compose.onNodeWithTag("steer-box").assertIsDisplayed()
        compose.onNodeWithTag("steer-task").assertIsDisplayed().assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("crew-stop").assertIsDisplayed().assertHeightIsAtLeast(48.dp)
        val footBounds = compose.onNodeWithTag("record-foot").fetchSemanticsNode().boundsInRoot
        val stopBounds = compose.onNodeWithTag("crew-stop").fetchSemanticsNode().boundsInRoot
        val steerBounds = compose.onNodeWithTag("steer-task").fetchSemanticsNode().boundsInRoot
        assertTrue(stopBounds.top >= footBounds.top && stopBounds.bottom <= footBounds.bottom)
        assertTrue(steerBounds.top >= footBounds.top && steerBounds.bottom <= footBounds.bottom)
    }

    @Test fun coordinatorTasksPaneControlsMeet48dpMinimum() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val served = mutableMapOf(PhoneRequest.`board`.raw to boardJson(listOf(working)))
        startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("tasks-search-open").assertHeightIsAtLeast(48.dp).performClick()
        compose.onNodeWithTag("tasks-search-close").assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("task-t1").assertHeightIsAtLeast(48.dp)
    }

    @Test fun coordinatorBoardPushUpdatesStateEvenWithStaleDetail() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val failed = taskJson(id = "t1", status = "active", activity = "interrupted", continueOk = true)
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(working)),
            PhoneRequest.`detail`.raw to StandInComputer.json(working),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performClick()
        until {
            computer.answer()
            compose.onAllNodesWithTag("crew-stop").fetchSemanticsNodes().isNotEmpty() &&
                computer.invokes.any { it["channel"].text == PhoneRequest.`detail`.raw }
        }
        computer.answer()
        compose.waitForIdle()

        // Push interrupted state to board while inf:task:detail STILL serves stale working!
        served[PhoneRequest.`board`.raw] = boardJson(listOf(failed))
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:tasks", "payload" to boardJson(listOf(failed)))
        until { computer.answer(); compose.onAllNodesWithTag("continue-task").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("continue-task").assertIsEnabled()
        compose.onNodeWithTag("steer-task").assertIsNotEnabled()
        // Ctrl+C must not send interrupt when board says interrupted, even with stale detail.
        val before = computer.invokes.size
        compose.onNodeWithTag("task-record").performKeyInput {
            withKeyDown(Key.CtrlLeft) { pressKey(Key.C) }
        }
        compose.waitForIdle()
        assertFalse(computer.invokes.drop(before).any { it["channel"].text == PhoneRequest.`interrupt`.raw })
    }

    @Test fun coordinatorRemovedFromBoardDisablesControlsEvenWhileStaleDetailStillAccessible() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(working)),
            PhoneRequest.`detail`.raw to StandInComputer.json(working),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performClick()
        until {
            computer.answer()
            compose.onAllNodesWithTag("crew-stop").fetchSemanticsNodes().isNotEmpty() &&
                computer.invokes.any { it["channel"].text == PhoneRequest.`detail`.raw }
        }
        computer.answer()
        compose.waitForIdle()

        // Remove t1 from board while inf:task:detail STILL serves stale working!
        served[PhoneRequest.`board`.raw] = boardJson(emptyList())
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:tasks", "payload" to boardJson(emptyList()))
        until {
            computer.answer()
            compose.onAllNodesWithTag("task-removed").fetchSemanticsNodes().isNotEmpty()
        }
        compose.onNodeWithTag("crew-stop").assertIsNotEnabled()
        compose.onNodeWithTag("steer-task").assertIsNotEnabled()
        // Stale detail poll answers cannot re-enable actions.
        repeat(2) { computer.answer(); compose.waitForIdle() }
        compose.onNodeWithTag("task-removed").assertIsDisplayed()
        compose.onNodeWithTag("crew-stop").assertIsNotEnabled()
        compose.onNodeWithTag("steer-task").assertIsNotEnabled()
    }

    /** The open menu's Continue, as it was drawn: its own click, holding the entry and task that menu showed. */
    private fun drawnContinue(): () -> Boolean {
        compose.onNodeWithTag("task-t1").performTouchInput { longClick() }
        compose.onNodeWithTag("row-move-continue").assertIsEnabled()
        return compose.onNodeWithTag("row-move-continue").fetchSemanticsNode().config[SemanticsActions.OnClick].action!!
    }

    @Test fun coordinatorLongPressRechecksLiveStateBeforeContinue() {
        val failed = taskJson(id = "t1", status = "active", activity = "interrupted", continueOk = true) + ("group" to "working")
        val working = taskJson(id = "t1", status = "active", activity = "running") + ("group" to "working")
        val served = mutableMapOf(PhoneRequest.`board`.raw to boardJson(listOf(failed)))
        val (computer, session) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        val staleContinue = drawnContinue()

        // Board transitions to working before user taps Continue in the menu drawn for the failed task.
        served[PhoneRequest.`board`.raw] = boardJson(listOf(working))
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:tasks", "payload" to boardJson(listOf(working)))
        until { session.taskBoard.value?.tasks?.firstOrNull { it.id == "t1" }?.activity == "running" }
        val before = computer.invokes.size
        val said = compose.runOnIdle { staleContinue(); session.changeNotice.value?.words }
        assertTrue(
            "A tap on the stale Continue slot says why nothing ran: $said",
            said in setOf(context.getString(R.string.task_control_continue_unavailable), context.getString(R.string.task_control_action_unsupported)),
        )
        compose.waitForIdle()
        assertFalse(computer.invokes.drop(before).any { it["channel"].text == PhoneRequest.`run`.raw })
    }

    @Test fun coordinatorLongPressContinueRunsWhileLiveBoardStillAllowsIt() {
        val failed = taskJson(id = "t1", status = "active", activity = "interrupted", continueOk = true) + ("group" to "working")
        val served = mutableMapOf(PhoneRequest.`board`.raw to boardJson(listOf(failed)))
        val (computer, session) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        val continueTap = drawnContinue()
        val before = computer.invokes.size
        compose.runOnIdle { continueTap() }
        until {
            computer.answer()
            computer.invokes.drop(before).any { it["channel"].text == PhoneRequest.`run`.raw && it["args"].toString() == "[\"t1\",\"continue-task\"]" }
        }
        assertFalse(session.changeNotice.value?.words == context.getString(R.string.task_control_continue_unavailable))
    }

    @Test fun coordinatorAskingAndStartingRefuseSteerAndStopWithPlainReasons() {
        val asking = taskJson(id = "t1", status = "active", activity = "idle", waitingCardId = "c1")
        val starting = taskJson(id = "t1", status = "active", activity = "starting")
        val zeroStart = taskJson(id = "t1", status = "active", activity = "running", startedAt = 0L)
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(asking)),
            PhoneRequest.`detail`.raw to StandInComputer.json(asking),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("steer-box").fetchSemanticsNodes().isNotEmpty() }

        compose.onNodeWithTag("steer-box").performTextInput("Follow up")
        compose.onNodeWithTag("steer-task").assertIsNotEnabled()
        assertEquals(0, compose.onAllNodesWithTag("crew-stop").fetchSemanticsNodes().size)
        compose.onNodeWithText(context.getString(R.string.task_control_steer_waiting)).assertIsDisplayed()

        // Ctrl+Enter on asking must send nothing.
        val beforeAsk = computer.invokes.size
        compose.onNodeWithTag("steer-box").performKeyInput {
            withKeyDown(Key.CtrlLeft) { pressKey(Key.Enter) }
        }
        compose.waitForIdle()
        assertFalse(computer.invokes.drop(beforeAsk).any { it["channel"].text == PhoneRequest.`steer`.raw })

        // Transition to starting: still not steerable or stoppable.
        served[PhoneRequest.`board`.raw] = boardJson(listOf(starting))
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:tasks", "payload" to boardJson(listOf(starting)))
        until { computer.answer(); compose.onAllNodesWithText(context.getString(R.string.task_control_steer_starting)).fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("steer-task").assertIsNotEnabled()
        compose.onNodeWithTag("crew-stop").assertIsNotEnabled()

        // Running with zero startedAt: not steerable or stoppable.
        served[PhoneRequest.`board`.raw] = boardJson(listOf(zeroStart))
        computer.frame("t" to "push", "seq" to 2, "channel" to "inf:tasks", "payload" to boardJson(listOf(zeroStart)))
        until { computer.answer(); compose.onAllNodesWithText(context.getString(R.string.task_control_steer_unavailable)).fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("steer-task").assertIsNotEnabled()
        compose.onNodeWithTag("crew-stop").assertIsNotEnabled()
    }

    @Test fun coordinatorReadOnlyDisablesCrewmateAndInfoControlsAndSurfacesReason() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val failed = taskJson(id = "t1", status = "active", activity = "interrupted", continueOk = true)
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(working)),
            PhoneRequest.`detail`.raw to StandInComputer.json(working),
        )
        val (computer, _) = startCoordinator(served, access = "read")

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("steer-box").fetchSemanticsNodes().isNotEmpty() }

        compose.onNodeWithTag("steer-box").performTextInput("Try steering")
        compose.onNodeWithTag("steer-task").assertIsNotEnabled()
        compose.onNodeWithTag("crew-stop").assertIsNotEnabled()
        compose.onNodeWithText(context.getString(R.string.task_control_read_only)).assertIsDisplayed()
        val before = computer.invokes.size
        compose.onNodeWithTag("task-record").performKeyInput {
            withKeyDown(Key.CtrlLeft) { pressKey(Key.C) }
        }
        compose.waitForIdle()
        assertFalse(computer.invokes.drop(before).any { it["channel"].text == PhoneRequest.`interrupt`.raw })

        // Switch to Info tab on an interrupted task in read-only: Continue must be disabled.
        served[PhoneRequest.`board`.raw] = boardJson(listOf(failed))
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:tasks", "payload" to boardJson(listOf(failed)))
        compose.onNodeWithTag("record-tab-info").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("continue-task").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("continue-task").assertIsNotEnabled()
    }

    @Test fun coordinatorInfoContinueRechecksLiveBoardAndDisablesOnStaleDetail() {
        val failed = taskJson(id = "t1", status = "active", activity = "interrupted", continueOk = true)
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(failed)),
            PhoneRequest.`detail`.raw to StandInComputer.json(failed),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("continue-task").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("continue-task").assertIsEnabled()

        // Push working to board while detail still serves stale failed: Info Continue must disappear/disable.
        served[PhoneRequest.`board`.raw] = boardJson(listOf(working))
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:tasks", "payload" to boardJson(listOf(working)))
        until { computer.answer(); compose.onAllNodesWithTag("continue-task").fetchSemanticsNodes().isEmpty() }
    }

    @Test fun coordinatorSteerRefusalPreservesFailedAndNewTypedDraftWithoutAutoSend() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val crew = StandInComputer.json(mapOf(
            "taskId" to "t1", "earlier" to 0, "revision" to "t1:1",
            "lines" to listOf(mapOf("id" to "brief", "kind" to "brief", "text" to "Garden club hero photo")),
        ))
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(working)),
            PhoneRequest.`detail`.raw to StandInComputer.json(working),
            PhoneRequest.`crew`.raw to crew,
            PhoneRequest.`live`.raw to StandInComputer.json(mapOf("text" to "", "since" to 1_700_000_000_000L)),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("steer-box").fetchSemanticsNodes().isNotEmpty() }

        compose.onNodeWithTag("steer-box").performTextInput("First steer")
        compose.onNodeWithTag("steer-task").assertIsEnabled().performClick()
        until { computer.invokes.any { it["channel"].text == PhoneRequest.`steer`.raw } }

        // User types new text while the first steer is still in flight.
        compose.onNodeWithTag("steer-box").assertTextEquals("").performTextInput("New typed")
        val steerInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`steer`.raw }
        val steerCountBeforeRefusal = computer.invokes.count { it["channel"].text == PhoneRequest.`steer`.raw }
        computer.frame("t" to "result", "id" to steerInvoke["id"].whole, "ok" to false, "error" to "Steer refused")
        until {
            computer.answer()
            compose.onAllNodesWithTag("task-change-notice").fetchSemanticsNodes().isNotEmpty()
        }

        // Failed words come first, separated by one newline from new typed words, and never auto-sent.
        compose.onNodeWithTag("steer-box").assertTextEquals("First steer\nNew typed")
        assertEquals(steerCountBeforeRefusal, computer.invokes.count { it["channel"].text == PhoneRequest.`steer`.raw })
    }

    @Test fun coordinatorSteerRefusalDoesNotDuplicateIdenticalAndKeepsDisabledState() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val interrupted = taskJson(id = "t1", status = "active", activity = "interrupted", continueOk = true)
        val crew = StandInComputer.json(mapOf(
            "taskId" to "t1", "earlier" to 0, "revision" to "t1:1",
            "lines" to listOf(mapOf("id" to "brief", "kind" to "brief", "text" to "Garden club hero photo")),
        ))
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(working)),
            PhoneRequest.`detail`.raw to StandInComputer.json(working),
            PhoneRequest.`crew`.raw to crew,
            PhoneRequest.`live`.raw to StandInComputer.json(mapOf("text" to "", "since" to 1_700_000_000_000L)),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("steer-box").fetchSemanticsNodes().isNotEmpty() }

        compose.onNodeWithTag("steer-box").performTextInput("Same steer")
        compose.onNodeWithTag("steer-task").assertIsEnabled().performClick()
        until { computer.invokes.any { it["channel"].text == PhoneRequest.`steer`.raw } }

        // User retypes identical words and task transitions to non-steerable before refusal arrives.
        compose.onNodeWithTag("steer-box").performTextInput("Same steer")
        served[PhoneRequest.`board`.raw] = boardJson(listOf(interrupted))
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:tasks", "payload" to boardJson(listOf(interrupted)))
        until { runCatching { compose.onNodeWithTag("steer-task").assertIsNotEnabled() }.isSuccess }

        val steerInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`steer`.raw }
        val steerCountBeforeRefusal = computer.invokes.count { it["channel"].text == PhoneRequest.`steer`.raw }
        computer.frame("t" to "result", "id" to steerInvoke["id"].whole, "ok" to false, "error" to "Steer refused")
        until { compose.onAllNodesWithTag("task-change-notice").fetchSemanticsNodes().isNotEmpty() }

        // Identical words are not duplicated, disabled state stays, and nothing is auto-sent.
        compose.onNodeWithTag("steer-box").assertTextEquals("Same steer")
        compose.onNodeWithTag("steer-task").assertIsNotEnabled()
        assertEquals(steerCountBeforeRefusal, computer.invokes.count { it["channel"].text == PhoneRequest.`steer`.raw })
    }

    @Test fun coordinatorSteerRefusalDoesNotRestoreIntoAnotherTask() {
        val t1 = taskJson(id = "t1", status = "active", activity = "running")
        val t2 = taskJson(id = "t2", status = "active", activity = "running")
        val crew1 = StandInComputer.json(mapOf("taskId" to "t1", "earlier" to 0, "revision" to "t1:1", "lines" to emptyList<Any>()))
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(t1, t2)),
            PhoneRequest.`detail`.raw to StandInComputer.json(t1),
            PhoneRequest.`crew`.raw to crew1,
            PhoneRequest.`live`.raw to StandInComputer.json(mapOf("text" to "", "since" to 1_700_000_000_000L)),
        )
        val (computer, _) = startCoordinator(served)

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performClick()
        until { computer.answer(); compose.onAllNodesWithTag("steer-box").fetchSemanticsNodes().isNotEmpty() }

        compose.onNodeWithTag("steer-box").performTextInput("Steer for t1")
        compose.onNodeWithTag("steer-task").assertIsEnabled().performClick()
        until { computer.invokes.any { it["channel"].text == PhoneRequest.`steer`.raw } }

        // Close t1 and open t2 while t1's steer is still in flight.
        compose.onNodeWithTag("record-back").performClick()
        served[PhoneRequest.`detail`.raw] = StandInComputer.json(t2)
        served[PhoneRequest.`crew`.raw] = StandInComputer.json(mapOf("taskId" to "t2", "earlier" to 0, "revision" to "t2:1", "lines" to emptyList<Any>()))
        compose.onNodeWithTag("task-t2").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performClick()
        until { compose.onAllNodesWithTag("steer-box").fetchSemanticsNodes().isNotEmpty() }
        compose.onNodeWithTag("steer-box").performTextInput("Draft on t2")

        val steerInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`steer`.raw }
        computer.frame("t" to "result", "id" to steerInvoke["id"].whole, "ok" to false, "error" to "Steer refused")
        ShadowLooper.idleMainLooper(500, TimeUnit.MILLISECONDS)
        compose.waitForIdle()

        // t2's draft must remain untouched.
        compose.onNodeWithTag("steer-box").assertTextEquals("Draft on t2")
    }

    /**
     * Holds the keyboard `imeBottomPx` tall (0 closes it). The window's own insets reach the host again whenever the
     * layout changes and would clear a single dispatch, so the height is applied by a listener on the host's parent that
     * rewrites every pass of the insets on their way down.
     */
    private fun dispatchIme(hostView: View, imeBottomPx: Int) {
        compose.runOnUiThread {
            val parent = (hostView.parent as? View) ?: hostView
            ViewCompat.setOnApplyWindowInsetsListener(parent) { view, insets ->
                val withIme = WindowInsetsCompat.Builder(insets)
                    .setInsets(
                        WindowInsetsCompat.Type.ime(),
                        if (imeBottomPx > 0) Insets.of(0, 0, 0, imeBottomPx) else Insets.NONE,
                    )
                    .setVisible(WindowInsetsCompat.Type.ime(), imeBottomPx > 0)
                    .build()
                ViewCompat.onApplyWindowInsets(view, withIme)
            }
            parent.requestApplyInsets()
        }
        compose.waitForIdle()
    }

    @Test @Config(qualifiers = "w640dp-h360dp-land-xxhdpi", fontScale = 1.35f)
    fun coordinatorCompactLandscapeWorkspaceRecordImeKeepsSteerAndStopAboveIme() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val served = mutableMapOf(
            PhoneRequest.`board`.raw to boardJson(listOf(working)),
            PhoneRequest.`detail`.raw to StandInComputer.json(working),
        )
        var hostView: View? = null
        val (computer, _) = startCoordinator(served) { hostView = it }

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("task-t1").performClick()
        compose.onNodeWithTag("record-tab-crewmate").performScrollTo().assertIsDisplayed().performClick()
        until { computer.answer(); compose.onAllNodesWithTag("steer-box").fetchSemanticsNodes().isNotEmpty() }

        compose.onNodeWithTag("steer-box").performClick()
        compose.onNodeWithTag("steer-box").performTextInput("Keep caption short")

        val view = checkNotNull(hostView)
        val imePx = with(compose.density) { 202.dp.roundToPx() }
        dispatchIme(view, imePx)

        val visibleBottom = view.rootView.height.toFloat() - imePx
        assertEquals(0, compose.onAllNodesWithTag("settings-button").fetchSemanticsNodes().size)
        assertEquals(0, compose.onAllNodesWithTag("phone-tabs").fetchSemanticsNodes().size)

        compose.onNodeWithTag("record-back").assertIsDisplayed().assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("steer-box").assertIsDisplayed().assertIsFocused().assertTextContains("Keep caption short")
        compose.onNodeWithTag("steer-task").assertIsDisplayed().assertIsEnabled().assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("crew-stop").assertIsDisplayed().assertIsEnabled().assertHeightIsAtLeast(48.dp)

        val backBounds = compose.onNodeWithTag("record-back").fetchSemanticsNode().boundsInRoot
        val footBounds = compose.onNodeWithTag("record-foot").fetchSemanticsNode().boundsInRoot
        val steerBounds = compose.onNodeWithTag("steer-task").fetchSemanticsNode().boundsInRoot
        val stopBounds = compose.onNodeWithTag("crew-stop").fetchSemanticsNode().boundsInRoot
        assertTrue("record-back ($backBounds) must not overlap record-foot ($footBounds)", backBounds.bottom <= footBounds.top)
        assertTrue("steer-task ($steerBounds) must stay above IME ($visibleBottom)", steerBounds.bottom <= visibleBottom)
        assertTrue("crew-stop ($stopBounds) must stay above IME ($visibleBottom)", stopBounds.bottom <= visibleBottom)

        // Dismiss IME: global chrome returns, draft stays, back closes record.
        dispatchIme(view, 0)
        compose.onNodeWithTag("settings-button").assertIsDisplayed()
        compose.onNodeWithTag("phone-tabs").assertIsDisplayed()
        compose.onNodeWithTag("steer-box").assertTextContains("Keep caption short")
        compose.onNodeWithTag("record-back").performClick()
        compose.onNodeWithTag("tasks-pane").assertIsDisplayed()
    }

    @Test @Config(qualifiers = "w640dp-h360dp-land-xxhdpi", fontScale = 1.35f)
    fun coordinatorCompactLandscapeWorkspaceTasksSearchImeKeepsSearchAndRowsVisible() {
        val working = taskJson(id = "t1", status = "active", activity = "running")
        val served = mutableMapOf(PhoneRequest.`board`.raw to boardJson(listOf(working)))
        var hostView: View? = null
        startCoordinator(served) { hostView = it }

        compose.onNodeWithTag("tab-tasks").performClick()
        compose.onNodeWithTag("tasks-search-open").performClick()
        compose.onNodeWithTag("tasks-search").performTextInput("Garden")

        val view = checkNotNull(hostView)
        val imePx = with(compose.density) { 202.dp.roundToPx() }
        dispatchIme(view, imePx)

        val visibleBottom = view.rootView.height.toFloat() - imePx
        assertEquals(0, compose.onAllNodesWithTag("settings-button").fetchSemanticsNodes().size)
        assertEquals(0, compose.onAllNodesWithTag("phone-tabs").fetchSemanticsNodes().size)
        compose.onNodeWithTag("tasks-search").assertIsDisplayed()
        compose.onNodeWithTag("tasks-search-close").assertIsDisplayed().assertHeightIsAtLeast(48.dp)
        compose.onNodeWithTag("task-t1").assertIsDisplayed()
        val searchBounds = compose.onNodeWithTag("tasks-search").fetchSemanticsNode().boundsInRoot
        assertTrue("tasks-search ($searchBounds) must stay above IME ($visibleBottom)", searchBounds.bottom <= visibleBottom)

        dispatchIme(view, 0)
        compose.onNodeWithTag("settings-button").assertIsDisplayed()
        compose.onNodeWithTag("phone-tabs").assertIsDisplayed()
    }
}
