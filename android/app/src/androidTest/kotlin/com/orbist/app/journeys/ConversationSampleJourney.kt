package com.orbist.app.journeys

import android.graphics.Rect
import android.view.KeyEvent
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.semantics.getOrNull
import androidx.compose.ui.test.ComposeTimeoutException
import androidx.compose.ui.test.SemanticsMatcher
import androidx.compose.ui.test.hasAnyAncestor
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.hasText
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performTextInput
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.test.uiautomator.UiDevice
import com.orbist.app.JoinedStore
import com.orbist.app.MainActivity
import com.orbist.app.PhoneKeys
import com.orbist.kit.PhoneKeptMacs
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import java.io.File
import java.security.KeyStore

/**
 * Conversation and project scope in the sample (design/gpui-redesign/design.md, "Home and scope" and "Conversation";
 * docs/mobile-plan.md step C). Standalone: the sample alone, no computer joined and no test home. Data: the sample's own
 * English words, its Garden club project (`p-sample`) and its Observatory project (`p-observatory`). Completion:
 * Conversation opens before the first send and opens a waiting question on Home; a search finds one loaded round,
 * says when nothing matches and clears; each project keeps its own unsent draft; and after a send with the soft
 * keyboard up, the waiting question's answers stay above the keyboard.
 *
 * Run: `adb shell am instrument -w -e class com.orbist.app.journeys.ConversationSampleJourney
 * dev.orbist.android.test/androidx.test.runner.AndroidJUnitRunner` on an emulator with the app's data cleared.
 *
 * The landscape case, `searchStaysAboveTheKeyboardOnItsSide`, turns the phone itself and turns it upright again in a
 * `finally`, so it runs with the others. To run it alone, at the compact 640 by 360 dp landscape window and at both text
 * sizes, set `adb shell settings put system font_scale 1.0` (then `1.35`) and add
 * `-e method searchStaysAboveTheKeyboardOnItsSide` to the command above; put `font_scale` back to 1.0 afterwards.
 *
 * Each case stands alone. The sample outlives the Activity the rule recreates for every case, so a case starts by
 * leaving any sample still open, with its keyboard and sheets put away, and opening a new one; and it ends by leaving
 * it again. A joined computer stops every case before the sample opens, so no case can reach a real home.
 */
@RunWith(AndroidJUnit4::class)
class ConversationSampleJourney {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()

    private val instrumentation = InstrumentationRegistry.getInstrumentation()
    private val device = UiDevice.getInstance(instrumentation)
    private val photo = hasTestTag("card-sample-photo")

    @Before fun openSample() {
        assertNoHome("before the sample opens")
        waitFor("the first screen or a sample left open") { exists(hasTestTag("open-sample")) || sampleOpen() }
        leaveSample()
        // The first screen scrolls, and on a short window or with large text the sample's button sits below its fold.
        compose.onNodeWithTag("open-sample").performScrollTo().performClick()
        waitFor("the sample's photo card") { exists(photo) }
    }

    @After fun closeSample() {
        try {
            leaveSample()
        } finally {
            assertNoHome("after the case")
            val keys = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
            assertFalse("The sample made no phone key", keys.containsAlias(PhoneKeys.ALIAS))
        }
    }

    @Test fun conversationOpensBeforeFirstSendAndLeadsToTheWaitingQuestion() {
        assertFalse("Nothing was sent yet", exists(hasTestTag("last-turn")))
        compose.onNodeWithTag("open-conversation").performClick()
        waitFor("Conversation before the first send") { exists(hasTestTag("conversation-sheet")) }

        compose.onNodeWithTag("conversation-show-cards").performClick()
        val waiting = hasTestTag("conversation-section-waiting")
        waitFor("Waiting on you") { exists(waiting) }
        val question = hasAnyAncestor(waiting) and hasText(PHOTO_TITLE)
        assertTrue("The photo question waits on you", exists(question))
        compose.onNode(question, useUnmergedTree = true).performClick()

        waitFor("Conversation to close on the pick") { !exists(hasTestTag("conversation-sheet")) }
        waitFor("the question on Home") { exists(hasTestTag("card-action-sunflowers") and hasAnyAncestor(photo)) }
    }

    @Test fun searchFindsALoadedRoundSaysNoMatchesAndClears() {
        send("When is the plant swap?")
        send("Which seeds do we order?")
        compose.onNodeWithTag("open-conversation").performClick()
        waitFor("Conversation") { exists(hasTestTag("conversation-sheet")) }
        waitFor("both rounds") { said("When is the plant swap?") && said("Which seeds do we order?") }

        compose.onNodeWithTag("conversation-search").performTextInput("swap")
        waitFor("the one matching round") { said("When is the plant swap?") && !said("Which seeds do we order?") }
        assertTrue(
            "The count names one matching round of the loaded rounds",
            exists(hasText("1 matching round in", substring = true)),
        )
        assertFalse(exists(hasTestTag("conversation-no-matches")))

        compose.onNodeWithTag("conversation-search").performTextClearance()
        compose.onNodeWithTag("conversation-search").performTextInput("zzqx")
        waitFor("no matches") { exists(hasTestTag("conversation-no-matches")) }
        assertFalse("No round shows for words nobody wrote", said("When is the plant swap?"))

        compose.onNodeWithTag("conversation-clear-search").performClick()
        waitFor("every loaded round again") { said("When is the plant swap?") && said("Which seeds do we order?") }
        assertFalse(exists(hasTestTag("conversation-no-matches")))
        assertEquals("Clear empties the search", "", fieldText("conversation-search"))
    }

    @Test fun eachProjectKeepsItsOwnDraft() {
        choose("p-sample")
        type("garden draft")
        choose("p-observatory")
        waitFor("Observatory's empty message box") { fieldText("message-input") == "" }
        type("sky draft")
        choose("p-sample")
        waitFor("Garden club's draft back") { fieldText("message-input") == "garden draft" }
        choose("all")
        waitFor("All projects' own empty draft") { fieldText("message-input") == "" }
        choose("p-observatory")
        waitFor("Observatory's draft back") { fieldText("message-input") == "sky draft" }
    }

    @Test fun waitingQuestionStaysReachableAfterSendingWithTheKeyboardUp() {
        compose.onNodeWithTag("message-input").performClick()
        compose.onNodeWithTag("message-input").performTextInput("When is the plant swap?")
        val window = compose.activity.window
        val keyboard = {
            compose.runOnUiThread {
                ViewCompat.getRootWindowInsets(window.decorView)?.getInsets(WindowInsetsCompat.Type.ime())?.bottom ?: 0
            }
        }
        waitFor("the soft keyboard") { keyboard() > 0 }
        compose.onNodeWithTag("send-button").performClick()
        waitFor("the sample's reply") { exists(hasTestTag("last-turn-reply") and hasText(SAMPLE_REPLY, substring = true)) }

        // Either the keyboard went away with the send, or the answer is scrolled into the room left above it. A node
        // clipped out of view reports empty bounds, so the answer must show at full size inside that room.
        val answer = hasTestTag("card-action-sunflowers") and hasAnyAncestor(photo)
        compose.onNode(answer).performScrollTo()
        compose.waitForIdle()
        val node = compose.onNode(answer).fetchSemanticsNode()
        val bounds = node.boundsInWindow
        val open = compose.runOnUiThread { window.decorView.height - keyboard() }
        assertTrue("The question's answer shows after a send, not clipped away", !bounds.isEmpty && bounds.top >= 0f)
        assertEquals("The answer shows at its full height", node.size.height.toFloat(), bounds.height, 1f)
        assertTrue("The question's answer sits above the keyboard after a send", bounds.bottom <= open)
        compose.onNode(answer).performClick()
        waitFor("the answered question to leave") { !exists(photo) }
    }

    /**
     * On its side the keyboard leaves a short room above it. While typing a search there, the field and its clear button
     * show whole, inside the sheet and above the keyboard's own window, at a full tap size, and the result shows below
     * them; real taps on the screen focus the field and clear it. Bounds are the screen's, read through accessibility from
     * the sheet's window and the input method's window, so the sheet's own window offset, a cutout or the density
     * cannot fake a pass.
     */
    @Test fun searchStaysAboveTheKeyboardOnItsSide() {
        var failure: Throwable? = null
        try {
            device.setOrientationLeft()
            waitFor("the window on its side") {
                val decor = compose.activity.window.decorView
                device.displayWidth > device.displayHeight && compose.runOnUiThread { decor.width > decor.height }
            }
            waitFor("the sample on its side") { exists(hasTestTag("open-conversation")) }
            compose.onNodeWithTag("open-conversation").performClick()
            waitFor("Conversation on its side") { exists(hasTestTag("conversation-sheet")) }

            // The field shows before the keyboard does; a finger on its middle brings the keyboard up.
            val field = waitForShown("the search field before the keyboard") { shown("conversation-search") }
            device.click(field.centerX(), field.centerY())
            waitFor("the keyboard for the search") { CardNodes.keyboard(instrumentation)?.isEmpty == false }

            instrumentation.sendStringSync("nova")
            waitFor("the typed search") { fieldText("conversation-search") == "nova" }
            // No sample round holds "nova", so the result is the no-matches line.
            waitFor("the search's result") { exists(hasTestTag("conversation-no-matches")) }
            val clear = roomAboveKeyboard()

            // A finger on the clear button's middle empties the search, with the keyboard still up.
            device.click(clear.centerX(), clear.centerY())
            waitFor("Clear to empty the search") { fieldText("conversation-search") == "" }
            waitFor("the result for nothing to go") { !exists(hasTestTag("conversation-no-matches")) }
            assertFalse("Clear leaves with the words", exists(hasTestTag("conversation-clear-search")))
        } catch (error: Throwable) {
            failure = error
            throw error
        } finally {
            upright(failure)
        }
    }

    /**
     * Turns the phone upright and frees its rotation, trying every step. A step that fails joins the case's own failure
     * when there is one, so neither hides the other, and fails the case when it otherwise passed.
     */
    private fun upright(failure: Throwable?) {
        val steps = listOf(
            { device.setOrientationNatural() },
            { device.unfreezeRotation() },
            { waitFor("the window upright again") { device.displayWidth < device.displayHeight } },
        )
        val problems = steps.mapNotNull { step -> runCatching(step).exceptionOrNull() }
        if (failure != null) problems.forEach(failure::addSuppressed)
        else problems.firstOrNull()?.let { first -> problems.drop(1).forEach(first::addSuppressed); throw first }
    }

    /**
     * Waits until, with the keyboard up, the search field and its clear button show whole inside the sheet above the
     * keyboard's window, the clear button is a full tap target, and the result's top shows above the keyboard, and all of
     * it holds still between two reads; returns the clear button's place on the screen. On a timeout the failure names
     * every part that missed.
     */
    private fun roomAboveKeyboard(): Rect {
        val density = instrumentation.targetContext.resources.displayMetrics.density
        val target = (TAP_DP * density).toInt()
        var problems = listOf<String>()
        var clear: Rect? = null
        var before: List<Rect?> = emptyList()
        try {
            compose.waitUntil(WAIT_MS) {
                val nodes = CardNodes.read(instrumentation)
                val keyboard = CardNodes.keyboard(instrumentation)?.takeIf { !it.isEmpty }
                val sheet = nodes.firstOrNull { it.id == "conversation-sheet" }?.bounds
                val found = mutableListOf<String>()
                if (keyboard == null) found += "the keyboard is down"
                if (sheet == null) found += "the sheet is gone"
                fun whole(tag: String, tap: Boolean): Rect? {
                    val node = nodes.firstOrNull { it.id == tag }
                    val size = runCatching { compose.onNodeWithTag(tag, useUnmergedTree = true).fetchSemanticsNode().size }.getOrNull()
                    val shown = node?.bounds
                    when {
                        node == null || size == null || shown == null || !node.visible || shown.isEmpty -> found += "$tag does not show"
                        shown.height() < size.height - 1 || shown.width() < size.width - 1 ->
                            found += "$tag shows ${shown.height()} of ${size.height} px tall and ${shown.width()} of ${size.width} px wide"
                        sheet != null && !sheet.contains(shown) -> found += "$tag at $shown leaves the sheet at $sheet"
                        keyboard != null && shown.bottom > keyboard.top -> found += "$tag foot ${shown.bottom} is behind the keyboard's top ${keyboard.top}"
                        tap && minOf(shown.width(), shown.height()) < target - 1 -> found += "$tag is ${shown.width()} by ${shown.height()} px, under $TAP_DP dp"
                        else -> return shown
                    }
                    return null
                }
                val search = whole("conversation-search", tap = false)
                clear = whole("conversation-clear-search", tap = true)
                val result = nodes.firstOrNull { it.id == "conversation-no-matches" }?.bounds
                // Two reads alike, so the keyboard's slide and the sheet's fit are over before a finger presses Clear.
                val now = listOf(keyboard, sheet, search, clear, result)
                if (now != before) found += "the sheet is still moving"
                before = now
                val room = if (result == null || keyboard == null || sheet == null) 0
                    else minOf(result.bottom, keyboard.top) - maxOf(result.top, sheet.top)
                if (room < minOf(target, result?.height() ?: target)) found += "the result shows ${maxOf(room, 0)} px above the keyboard"
                problems = found
                found.isEmpty()
            }
        } catch (error: ComposeTimeoutException) {
            throw AssertionError("On its side with the keyboard up the search must stay usable: ${problems.joinToString("; ")}", error)
        }
        return clear ?: throw AssertionError("The clear button never showed")
    }

    /** A tagged node's place on the screen, from the accessibility tree, when it shows. */
    private fun shown(tag: String): Rect? =
        CardNodes.read(instrumentation).firstOrNull { it.id == tag && it.visible && !it.bounds.isEmpty }?.bounds

    private fun waitForShown(what: String, place: () -> Rect?): Rect {
        var found: Rect? = null
        waitFor(what) { place()?.also { found = it } != null }
        return found!!
    }

    private fun send(words: String) {
        compose.onNodeWithTag("message-input").performTextInput(words)
        compose.onNodeWithTag("send-button").performClick()
        waitFor("the sent words in the last turn") { exists(hasAnyAncestor(hasTestTag("last-turn")) and hasText(words, substring = true)) }
        waitFor("the composer to empty") { fieldText("message-input") == "" }
    }

    private fun type(words: String) {
        compose.onNodeWithTag("message-input").performTextInput(words)
        waitFor("the draft $words") { fieldText("message-input") == words }
    }

    /** Picks a project, or all projects, in the Filter sheet, which closes on the pick. */
    private fun choose(project: String) {
        putAway()
        compose.onNodeWithTag("project-filter").performClick()
        waitFor("the Filter sheet") { exists(hasTestTag("filter-sheet")) }
        compose.onNodeWithTag("filter-$project").performScrollTo().performClick()
        waitFor("the Filter sheet to close") { !exists(hasTestTag("filter-sheet")) }
    }

    private fun sampleOpen(): Boolean = exists(hasTestTag("leave-sample")) || exists(hasTestTag("message-input"))

    /** Leaves a sample still open, once its keyboard and sheets are put away, and waits for the first screen. */
    private fun leaveSample() {
        if (!sampleOpen()) return
        putAway()
        waitFor("Leave the sample") { exists(hasTestTag("leave-sample")) }
        compose.onNodeWithTag("leave-sample").performClick()
        waitFor("the first screen after leaving the sample") { exists(hasTestTag("open-sample")) && !sampleOpen() }
    }

    /**
     * Closes open sheets, then puts the keyboard away on bare Home. A sheet is a dialog that owns its keyboard, which the
     * Activity's window cannot hide, so the sheets go first, by Back.
     */
    private fun putAway() {
        closeSheets()
        hideKeyboard()
    }

    /**
     * Closes open sheets with Back, one press at a time and only while a sheet shows: a press with no sheet open, or a
     * second one sent while a sheet still slides away, would reach the workspace and could finish the Activity. Each
     * sheet may take two presses, the first putting its keyboard away.
     */
    private fun closeSheets() {
        val open = { SHEETS.any { exists(hasTestTag(it)) } }
        repeat(2 * SHEETS.size) {
            if (!open()) return@repeat
            instrumentation.sendKeyDownUpSync(KeyEvent.KEYCODE_BACK)
            try {
                compose.waitUntil(SHEET_MS) { !open() }
            } catch (_: ComposeTimeoutException) {
                // Still open, for example when the first Back only put the sheet's keyboard away: press again.
            }
        }
        waitFor("every sheet to close") { !open() }
        assertFalse("Back closed only sheets, never the workspace", compose.activity.isFinishing)
    }

    /** Puts the Activity's soft keyboard away, with no sheet open, and waits until the window no longer makes room for it. */
    private fun hideKeyboard() {
        val window = compose.activity.window
        compose.runOnUiThread { WindowCompat.getInsetsController(window, window.decorView).hide(WindowInsetsCompat.Type.ime()) }
        waitFor("the keyboard to close") {
            compose.runOnUiThread { ViewCompat.getRootWindowInsets(window.decorView)?.isVisible(WindowInsetsCompat.Type.ime()) != true }
        }
    }

    /** The sample is standalone: a joined computer would let a case reach a real home, so it stops the case. */
    private fun assertNoHome(whenever: String) {
        val files = instrumentation.targetContext.noBackupFilesDir
        assertEquals("No joined computer is kept $whenever", PhoneKeptMacs(), JoinedStore(files).read())
        assertFalse("No joined computers file is written $whenever", File(files, "kept.json").exists())
    }

    private fun said(words: String): Boolean =
        exists(hasAnyAncestor(hasTestTag("conversation-scroll")) and hasText(words, substring = true))

    private fun fieldText(tag: String): String =
        compose.onNodeWithTag(tag).fetchSemanticsNode().config.getOrNull(SemanticsProperties.EditableText)?.text ?: ""

    private fun exists(matcher: SemanticsMatcher): Boolean =
        compose.onAllNodes(matcher, useUnmergedTree = true).fetchSemanticsNodes().isNotEmpty()

    private fun waitFor(what: String, condition: () -> Boolean) {
        try {
            compose.waitUntil(WAIT_MS, condition)
        } catch (error: ComposeTimeoutException) {
            throw AssertionError("Waited for $what", error)
        }
    }

    private companion object {
        const val WAIT_MS = 15_000L
        /** How long one Back waits for a sheet to slide away before the next press. */
        const val SHEET_MS = 3_000L
        /** Android's least tap target (design/gpui-redesign/design.md, "Home and scope"). */
        const val TAP_DP = 48
        val SHEETS = listOf("conversation-sheet", "filter-sheet", "settings-sheet")
        const val PHOTO_TITLE = "Pick the photo for the garden club’s home page"
        const val SAMPLE_REPLY = "This is a sample, so your message stayed on this phone."
    }
}
