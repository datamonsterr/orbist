package com.orbist.app

import android.app.Application
import androidx.compose.foundation.layout.Column
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performImeAction
import androidx.compose.ui.test.performTextInput
import androidx.test.core.app.ApplicationProvider
import com.orbist.kit.PhoneCard
import com.orbist.kit.PhoneJson
import com.orbist.kit.PhoneSession
import com.orbist.kit.PhoneWords
import com.orbist.kit.get
import com.orbist.kit.list
import com.orbist.kit.text
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(application = Application::class, sdk = [35], qualifiers = "w320dp-h480dp")
class CardNotesTest {
    @get:Rule val compose = createComposeRule()
    private val part = PhoneJson.parse("""{"key":"p","start":4,"line":2,"kind":"paragraph","excerpt":"one two","comment":""}""") as JsonObject
    private val range = JsonObject(part + ("span" to PhoneJson.parse("""{"start":0,"end":3}""")))
    private val edited = JsonObject(part + ("comment" to JsonPrimitive("check")))

    @Before fun words() {
        val context: Application = ApplicationProvider.getApplicationContext()
        PhoneWords.source = ResourceWords(context.resources, context.packageName)
    }

    @Test fun scopedPayloadPreservesTargetsAndOrder() {
        val notes = listOf(part).queuing(range).queuing(edited)
        assertEquals(listOf(edited, range), notes)
        val answers = listOf(PhoneJson.parse("""{"name":"choice","values":["yes"]}"""))
        val payload = replyPayload("reply", answers, "project", notes)
        assertEquals("project", payload["focusedProjectId"].text)
        assertEquals("reply", payload["text"].text)
        assertEquals(answers, payload["answers"].list)
        assertEquals(notes, payload["notes"].list)
        val plain = replyPayload("reply", answers, null, emptyList())
        assertNull(plain["focusedProjectId"])
        assertNull(plain["notes"])
        assertTrue(PhoneCard.canSendReply("", true))
        assertFalse(PhoneCard.canSendReply("x".repeat(4001), true))
    }

    @Test fun queueEditStaleAndRemove() {
        var pick by mutableStateOf<JsonObject?>(part)
        var notes by mutableStateOf(emptyList<JsonElement>())
        var stale = false
        var changed by mutableStateOf(false)
        compose.setContent {
            PhoneLook(dark = true) {
                Column {
                    pick?.let { NoteEditor(it, changed, { pick = null }) { written -> notes = notes.queuing(written); pick = null } }
                    if (notes.isNotEmpty()) QueuedNotes(notes, true, { _, result -> result(if (stale) PhoneCardWords.staleNote else null) },
                        { pick = it }, { notes = notes - it })
                }
            }
        }
        compose.onNodeWithTag("note-comment").performTextInput("check")
        compose.onNodeWithTag("note-queue").performClick()
        compose.onNodeWithText("check").assertIsDisplayed()
        compose.onNodeWithTag("queued-note-edit").performClick()
        compose.runOnIdle { changed = true }
        compose.onNodeWithTag("note-queue").assertIsNotEnabled()
        compose.runOnIdle { changed = false }
        compose.onNodeWithTag("note-comment").performImeAction()
        compose.runOnIdle { assertEquals(listOf(edited), notes); stale = true }
        compose.onNodeWithTag("queued-note-edit").performClick()
        compose.onNodeWithTag("queued-note-status").assertIsDisplayed()
        compose.onNodeWithTag("queued-note-remove").performClick()
        compose.runOnIdle { assertTrue(notes.isEmpty()) }
    }

    @Test fun sampleRoundTripAndRejectedSend() = runBlocking {
        val session = PhoneSession.sample(this)
        try {
            session.start()
            withTimeout(5000) {
                val card = session.cards.first { it.isNotEmpty() }.first()
                session.changesOff.first { it == null }
                assertTrue(session.cardNotes)
                session.drafts.note(card.id, listOf(range))
                session.sendCardReply(card, "", emptyList(), null, listOf(range), card.submission())
                assertNull(session.drafts.notes.value[card.id])
                session.threads.first { threads ->
                    threads[card.id]["messages"].list.any { it["notes"].list == listOf(range) && it["text"].text == "" }
                }
                session.sendCardReply(card, "together", emptyList(), "project", listOf(edited), card.submission())
                session.threads.first { threads ->
                    threads[card.id]["messages"].list.any { it["notes"].list == listOf(edited) && it["text"].text == "together" }
                }
                session.stop()
                session.sendCardReply(card, "retry", emptyList(), null, listOf(part, range), card.submission())
                session.drafts.note(card.id, listOf(edited))
                session.drafts.notes.first { it[card.id] == listOf(edited, range) }
                assertEquals("retry", session.drafts.words.value[card.id])
            }
        } finally { session.stop() }
    }
}
