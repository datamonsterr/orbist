package com.orbist.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import com.orbist.kit.PhoneCard
import com.orbist.kit.PhoneCardDrafts
import com.orbist.kit.PhoneCardRequest
import com.orbist.kit.PhoneIntent
import com.orbist.kit.PhoneIntentLedger
import com.orbist.kit.PhoneSession
import com.orbist.kit.PhoneJson
import com.orbist.kit.PhoneLimits
import com.orbist.kit.get
import com.orbist.kit.text
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

internal fun sameTarget(a: JsonElement, b: JsonElement) =
    a["key"] == b["key"] && a["start"] == b["start"] && a["span"] == b["span"]

internal fun List<JsonElement>.queuing(note: JsonElement): List<JsonElement> {
    val index = indexOfFirst { sameTarget(it, note) }
    return if (index < 0) this + note else toMutableList().apply { set(index, note) }
}

internal fun noteLabel(note: JsonElement) = PhoneCardWords.noteLabel(note["kind"].text.orEmpty(), note["excerpt"].text.orEmpty())
internal fun noteComment(note: JsonElement) = note["comment"].text?.takeIf { it.isNotEmpty() } ?: PhoneCardWords.emptyNote

internal fun replyPayload(text: String, answers: List<JsonElement>, project: String?, notes: List<JsonElement>) = PhoneJson.obj(
    "text" to JsonPrimitive(text), "answers" to JsonArray(answers), "focusedProjectId" to project?.let(::JsonPrimitive),
    "notes" to notes.takeIf { it.isNotEmpty() }?.let(::JsonArray),
)

internal fun PhoneSession.sendCardReply(
    card: PhoneCard, words: String, answers: List<JsonElement>, project: String?, notes: List<JsonElement>, submission: JsonElement,
) {
    val text = words.trim()
    val before = PhoneIntentLedger.captainMessages(threads.value[card.id])
    val sending = (listOf(text) + notes.map { "${noteLabel(it)}\n${noteComment(it)}" }).filter { it.isNotEmpty() }.joinToString("\n")
    val args = listOf(JsonPrimitive(card.id), replyPayload(text, answers, project, notes), submission, JsonPrimitive(false))
    drafts.type(card.id, "")
    drafts.note(card.id, emptyList())
    launch {
        runCatching {
            change(PhoneIntent.Kind.Reply(card.id, sending, before), PhoneCardRequest.reply, args,
                restore = {
                    if (cards.value.any { it.id == card.id && it.lifecycleId == card.lifecycleId }) drafts.restoreReply(card, words, notes)
                }, taps = true)
        }
    }
}

// Keep newer edits if the computer refuses a send after the captain started the next reply.
internal fun PhoneCardDrafts.restoreReply(card: PhoneCard, wordsSent: String, notesSent: List<JsonElement>) {
    if (words.value[card.id].isNullOrEmpty()) type(card.id, wordsSent)
    val now = notes.value[card.id].orEmpty()
    note(card.id, now + notesSent.filter { sent -> now.none { sameTarget(it, sent) } })
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun NoteEditor(note: JsonObject, changed: Boolean, cancel: () -> Unit, queue: (JsonObject) -> Unit) {
    val palette = LocalPalette.current
    var comment by remember(note) { mutableStateOf(note["comment"].text.orEmpty()) }
    var hint by remember(note) { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    val shape = RoundedCornerShape(PhoneTheme.cardRadius)
    val save = { if (!changed) queue(JsonObject(note + ("comment" to JsonPrimitive(comment)))) }
    Dialog(onDismissRequest = { if (comment.isEmpty() || comment == note["comment"].text) cancel() else hint = true }) {
        Column(
            Modifier.imePadding().fillMaxWidth().background(palette.raised, shape).border(1.dp, palette.lineStrong, shape)
                .verticalScroll(rememberScrollState()).padding(PhoneTheme.space3).testTag("note-editor"),
            verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2),
        ) {
            Text("${PhoneCardWords.annotate} ${note["kind"].text.orEmpty()}", style = PhoneFonts.callout, color = palette.text,
                modifier = Modifier.semantics { heading() })
            Text(note["excerpt"].text.orEmpty(), style = PhoneFonts.caption, color = palette.secondary, maxLines = 2)
            PhoneField(comment, { comment = it.take(PhoneLimits.reply); hint = false }, PhoneCardWords.notePlaceholder,
                modifier = Modifier.heightIn(max = 120.dp).focusRequester(focus), tag = "note-comment",
                label = PhoneCardWords.noteCommentLabel, keyboard = KeyboardOptions(imeAction = ImeAction.Done), onDone = save)
            if (changed) Text(PhoneCardWords.staleNote, style = PhoneFonts.caption, color = palette.warning)
            if (hint) Text(PhoneCardWords.noteDiscardHint, style = PhoneFonts.caption, color = palette.warning)
            FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space2)) {
                PhoneButton(PhoneCardWords.noteCancel, tag = "note-cancel", onClick = cancel)
                PhoneButton(PhoneCardWords.queueNote, primary = true, enabled = !changed, tag = "note-queue", onClick = save)
            }
        }
        LaunchedEffect(Unit) { focus.requestFocus() }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun QueuedNotes(
    notes: List<JsonElement>, enabled: Boolean, reveal: (JsonElement, (String?) -> Unit) -> Unit,
    edit: (JsonObject) -> Unit, remove: (JsonElement) -> Unit,
) {
    val palette = LocalPalette.current
    Column(Modifier.padding(horizontal = PhoneTheme.space4)) {
        Text(PhoneCardWords.queuedNotes(notes.size), style = PhoneFonts.caption, color = palette.accent, modifier = Modifier.testTag("queued-notes-count"))
        notes.forEach { note ->
            var failure by remember(note) { mutableStateOf<String?>(null) }
            CardNoteRow(note, queued = true)
            failure?.let { Text(it, style = PhoneFonts.caption, color = palette.warning, modifier = Modifier.testTag("queued-note-status")) }
            FlowRow(horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space2)) {
                PhoneButton(PhoneCardWords.noteEdit, enabled = enabled && note is JsonObject, tag = "queued-note-edit") {
                    reveal(note) { error ->
                        failure = error
                        if (error == null && note is JsonObject) edit(note)
                    }
                }
                PhoneButton(PhoneCardWords.noteRemove, tag = "queued-note-remove") { remove(note) }
            }
        }
    }
}
