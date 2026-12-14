package com.orbist.app

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.dp
import com.orbist.kit.PhoneCard
import com.orbist.kit.PhoneFormats
import com.orbist.kit.PhoneMessages
import com.orbist.kit.PhoneSentFile
import com.orbist.kit.PhoneSentPictures
import com.orbist.kit.PhoneSession
import com.orbist.kit.get
import com.orbist.kit.list
import com.orbist.kit.numeric
import com.orbist.kit.text
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull

// A closed card the computer opened again (docs/android.md, "Home"), read-only as the iPhone's past card is.

/** The past card's kind, in the iPhone's chip: Past, in mono on the window's background. */
@Composable
internal fun PastMark() {
    val palette = LocalPalette.current
    Text(
        PhoneMessages.`cardPastMark`(), style = PhoneFonts.micro, color = palette.secondary,
        modifier = Modifier.padding(bottom = 4.dp).background(palette.background, RoundedCornerShape(PhoneTheme.controlRadius))
            .padding(horizontal = PhoneTheme.space2, vertical = 4.dp).testTag("card-kind"),
    )
}

/** How the card ended and who ended it, then when. */
@Composable
internal fun PastEnding(card: PhoneCard) {
    val words = card.endingWords ?: return
    val at = card.value["ending"]["at"].numeric
    Text(
        if (at == null) words else "$words · ${PhoneFormats.dateTime(at)}", style = PhoneFonts.caption, color = LocalPalette.current.secondary,
        modifier = Modifier.padding(horizontal = PhoneTheme.space4).padding(top = PhoneTheme.space2).testTag("past-ending"),
    )
}

/** The choice the card's ending names, which its row draws chosen; a card closed with no choice names none. */
internal fun pastChosen(card: PhoneCard): String? =
    if (card.isPast && card.value["ending"]["how"].text != "closed") card.value["ending"]["actionId"].text else null

/** The words the closing choice carried from the card's field (the Mac's `anythingElseOf`). */
private fun sentWords(card: PhoneCard): String? =
    card.value["answers"].list.firstOrNull { it["name"].text == PhoneCardWords.anythingElse }?.get("written").text?.takeIf { it.isNotEmpty() }

/**
 * What went with the closing choice from the card's field, as the Mac's past card shows it: the lead with its words, its
 * notes as a sent reply draws them, its pictures small, or by name when the computer kept no link to them, and its files.
 */
@Composable
internal fun PastCarried(session: PhoneSession, card: PhoneCard) {
    val palette = LocalPalette.current
    val words = sentWords(card)
    val carried = card.value["carried"] ?: JsonNull
    Column(
        Modifier.fillMaxWidth().padding(horizontal = PhoneTheme.space4, vertical = PhoneTheme.space2),
        verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2),
    ) {
        if (words != null || carried != JsonNull) {
            Text(words?.let { "${PhoneCardWords.sentWithChoice} $it" } ?: PhoneCardWords.sentWithChoice,
                style = PhoneFonts.caption, color = palette.secondary, modifier = Modifier.testTag("past-sent-words"))
        }
        val notes = carried["notes"].list
        if (notes.isNotEmpty()) {
            Column(Modifier.fillMaxWidth().testTag("past-sent-notes"), verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2)) {
                notes.forEach { CardNoteRow(it) }
            }
        }
        val names = carried["pictures"].list.mapNotNull { it.text }
        val sent = PhoneSentPictures.of(carried["sent"])
        if (sent == null && names.isNotEmpty()) {
            Text(PhoneMessages.`cardPastPictures`(`count` = names.size, `names` = PhoneFormats.list(names)),
                style = PhoneFonts.caption, color = palette.secondary, modifier = Modifier.testTag("past-sent-pictures"))
        }
        SentRows(session, sent, PhoneSentFile.list(carried["files"]))
    }
}

/** One queued or sent note. A queued preview leaves room for Edit and Remove. */
@Composable
internal fun CardNoteRow(note: JsonElement, queued: Boolean = false, modifier: Modifier = Modifier) {
    val palette = LocalPalette.current
    Row(modifier.fillMaxWidth().height(IntrinsicSize.Min)) {
        Box(Modifier.width(2.dp).fillMaxHeight().background(if (queued) palette.accent else palette.lineStrong, RoundedCornerShape(1.dp)))
        Column(Modifier.padding(start = PhoneTheme.space3), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(noteLabel(note), style = PhoneFonts.caption, color = palette.secondary, maxLines = if (queued) 1 else Int.MAX_VALUE)
            Text(noteComment(note), style = PhoneFonts.caption, color = palette.text, maxLines = if (queued) 2 else Int.MAX_VALUE)
        }
    }
}
