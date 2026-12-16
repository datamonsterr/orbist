package com.orbist.app.journeys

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
import androidx.core.view.WindowInsetsCompat
import androidx.test.ext.junit.runners.AndroidJUnit4
import com.orbist.app.MainActivity
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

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
 */
@RunWith(AndroidJUnit4::class)
class ConversationSampleJourney {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()

    private val photo = hasTestTag("card-sample-photo")

    @Before fun openSample() {
        waitFor("the first screen") { exists(hasTestTag("open-sample")) }
        compose.onNodeWithTag("open-sample").performClick()
        waitFor("the sample's photo card") { exists(photo) }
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
        compose.onNodeWithTag("project-filter").performClick()
        waitFor("the Filter sheet") { exists(hasTestTag("filter-sheet")) }
        compose.onNodeWithTag("filter-$project").performScrollTo().performClick()
        waitFor("the Filter sheet to close") { !exists(hasTestTag("filter-sheet")) }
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
        const val PHOTO_TITLE = "Pick the photo for the garden club’s home page"
        const val SAMPLE_REPLY = "This is a sample, so your message stayed on this phone."
    }
}
