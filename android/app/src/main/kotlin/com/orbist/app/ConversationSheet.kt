package com.orbist.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.WindowInsetsSides
import androidx.compose.foundation.layout.only
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size

import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.itemsIndexed
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.input.TextFieldLineLimits
import androidx.compose.foundation.text.input.clearText
import androidx.compose.foundation.text.input.rememberTextFieldState
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.pluralStringResource
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.orbist.kit.CachedConversationRound
import com.orbist.kit.OutboxEntry
import com.orbist.kit.OutboxEntryStatus
import com.orbist.kit.OutboxRefusalReason
import com.orbist.kit.OutboxScope
import com.orbist.kit.OutboxState
import com.orbist.kit.PhoneConversation
import com.orbist.kit.PhoneConversationPage
import com.orbist.kit.PhoneConversationRound
import com.orbist.kit.PhoneError
import com.orbist.kit.PhoneFormats
import com.orbist.kit.PhoneLastTurn
import com.orbist.kit.PhoneMessages
import com.orbist.kit.PhoneOutboxCoordinator
import com.orbist.kit.PhoneReach
import com.orbist.kit.PhoneRequest
import com.orbist.kit.PhoneSession
import com.orbist.kit.RecoveredDraft
import kotlinx.coroutines.launch
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle

/** The desktop's page: as many rounds as one read answers by default (`CONVERSATION_PAGE`). */
private const val PAGE = 30

/**
 * The phone's Conversation, opened from the message box's rounds: Everything draws each round oldest first with day and
 * time marks, reading earlier pages as the reader scrolls up; Cards lists the cards waiting on the captain, then those
 * they answered. A card's tile brings it forward on Home. A computer from before the Conversation answers no read: the
 * last turn stands in, said so.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ConversationSheet(
    session: PhoneSession,
    focus: ProjectFocus,
    frosted: Boolean,
    onClose: () -> Unit,
    imeUp: Boolean = WindowInsets.isImeVisible,
    horizontalInsets: WindowInsets = WindowInsets.safeDrawing.only(WindowInsetsSides.Horizontal),
    outbox: PhoneOutboxCoordinator? = null,
    onCopyToDraft: ((RecoveredDraft) -> Unit)? = null,
) {
    val palette = LocalPalette.current
    val scope = rememberCoroutineScope()
    val lastTurnJson by session.lastTurn.collectAsState()
    val busy by session.firstmateBusy.collectAsState()
    val reach by session.reach.collectAsState()
    val cards by session.cards.collectAsState()
    val mac by session.mac.collectAsState()
    val boardFresh by session.boardFresh.collectAsState()
    val outboxState = outbox?.state?.collectAsState()?.value
    val turn = remember(lastTurnJson) { lastTurnJson?.let { runCatching { PhoneLastTurn.read(it) }.getOrNull() } }

    var cardsShown by rememberSaveable { mutableStateOf(false) }
    val searchState = rememberTextFieldState()
    var lastSearchScope by rememberSaveable { mutableStateOf<String?>(null) }
    val currentSearchScope = "${mac.pin}\u0000${focus.focus ?: "__all__"}"
    LaunchedEffect(currentSearchScope) {
        if (lastSearchScope != null && lastSearchScope != currentSearchScope) {
            searchState.clearText()
        }
        lastSearchScope = currentSearchScope
    }
    val shortWindow = LocalConfiguration.current.screenHeightDp < PhoneLayout.REGULAR_HEIGHT
    val compactSearch = !cardsShown && imeUp && shortWindow

    val cached = remember(focus.focus, mac.pin) { session.cachedConversation(focus.focus) }
    var rounds by remember(focus.focus, mac.pin) { mutableStateOf(cached?.rounds ?: emptyList()) }
    var more by remember(focus.focus, mac.pin) { mutableStateOf(cached?.more ?: false) }
    var read by remember(focus.focus, mac.pin) { mutableStateOf(cached?.read ?: false) }
    var partial by remember(focus.focus, mac.pin) { mutableStateOf(cached?.partial ?: false) }
    var readAt by remember(focus.focus, mac.pin) { mutableStateOf(cached?.readAt) }
    var readFor by remember(focus.focus, mac.pin) { mutableStateOf(focus.focus.takeIf { cached != null }) }
    var readingEarlier by remember(focus.focus, mac.pin) { mutableStateOf(false) }

    LaunchedEffect(focus.focus, mac.pin, outbox) {
        if (cached != null || outbox == null) return@LaunchedEffect
        val project = focus.focus
        val restored = outbox.cachedRounds(OutboxScope.fromProjectId(project))
        if (restored.isNotEmpty() && rounds.isEmpty() && focus.focus == project) {
            rounds = restored.map { it.toConversationRound() }
            more = false
            read = true
            partial = false
            readFor = project
        }
    }

    suspend fun page(before: PhoneConversationRound?, project: String?): PhoneConversationPage {
        val query = buildMap<String, JsonElement> {
            put("limit", JsonPrimitive(PAGE))
            before?.let { put("before", JsonObject(mapOf("at" to JsonPrimitive(it.at), "id" to JsonPrimitive(it.id)))) }
            project?.let { put("projectId", JsonPrimitive(it)) }
        }
        return PhoneConversationPage.read(session.read(PhoneRequest.`conversation`.raw, listOf(JsonObject(query))))
    }

    // Read on opening, again whenever the last turn moved or the focus did, and once the computer is back in reach.
    LaunchedEffect(lastTurnJson, focus.focus, reach, mac.pin) {
        if (reach != PhoneReach.InReach) return@LaunchedEffect
        val requestPin = mac.pin
        val project = focus.focus
        val asked = turn
        try {
            val newest = page(null, project)
            if (session.mac.value.pin != requestPin || focus.focus != project) return@LaunchedEffect
            // A page read across a message sent meanwhile cannot say which messages it holds; the turn's move reads again.
            if (PhoneConversation.sentSince(asked, turn) != 0) return@LaunchedEffect
            readAt = turn
            val kept = read && !partial && readFor == project
            val deeper = kept && rounds.size > newest.rounds.size
            val nextRounds = if (kept) PhoneConversation.merged(rounds, newest.rounds) else newest.rounds
            val nextMore = if (!deeper) newest.more else more
            rounds = nextRounds
            more = nextMore
            read = true; partial = false; readFor = project
            session.cacheConversation(project, PhoneSession.CachedConversation(nextRounds, nextMore, read = true, partial = false, readAt = turn))
            outbox?.let { coordinator ->
                scope.launch {
                    coordinator.cacheRounds(OutboxScope.fromProjectId(project), nextRounds.map { it.toCachedRound() }, replace = !deeper)
                }
            }
        } catch (refused: PhoneError.Refused) {
            if (session.mac.value.pin == requestPin && focus.focus == project && (!read || partial)) {
                read = true; partial = true; rounds = emptyList(); more = false
            }
        } catch (invalid: PhoneError.InvalidReply) {
            if (session.mac.value.pin == requestPin && focus.focus == project && (!read || partial)) {
                read = true; partial = true; rounds = emptyList(); more = false
            }
        } catch (error: kotlinx.coroutines.CancellationException) { throw error } catch (_: Exception) {}
    }

    fun readEarlier() {
        val oldest = rounds.lastOrNull() ?: return
        if (!read || partial || !more || readingEarlier) return
        val requestPin = mac.pin
        val project = readFor
        readingEarlier = true
        scope.launch {
            attempt { page(oldest, project) }.onSuccess { earlier ->
                if (session.mac.value.pin == requestPin && focus.focus == project && readFor == project) {
                    val nextRounds = PhoneConversation.merged(rounds, earlier.rounds)
                    rounds = nextRounds
                    more = earlier.more
                    session.cacheConversation(project, PhoneSession.CachedConversation(nextRounds, earlier.more, read = true, partial = false, readAt = readAt))
                    outbox?.let { coordinator ->
                        scope.launch {
                            coordinator.cacheRounds(OutboxScope.fromProjectId(project), nextRounds.map { it.toCachedRound() }, replace = false)
                        }
                    }
                }
            }
            readingEarlier = false
        }
    }

    val shown = PhoneConversation.strip(turn, if (read && !partial) rounds else null, readAt, count = Int.MAX_VALUE)
    val openCard: (String) -> Unit = { id ->
        val liveOrPast = cards.any { it.id == id } || session.pastCards.value.any { it.id == id }
        if (liveOrPast) {
            focus.letThrough(id)
            session.show(id)
            onClose()
        } else {
            onClose()
        }
    }

    PhoneSheet(frosted, onClose, tall = true, showDragHandle = !compactSearch) {
        Column(
            Modifier.fillMaxWidth()
                .fillMaxHeight(if (compactSearch) 1f else 0.92f)
                .windowInsetsPadding(horizontalInsets)
                .testTag("conversation-sheet"),
        ) {
            if (!compactSearch) {
                Text(
                    PhoneMessages.`shellConversationHeading`(), style = PhoneFonts.title, color = palette.text,
                    modifier = Modifier.padding(horizontal = PhoneTheme.space5).semantics { heading() },
                )
                SingleChoiceSegmentedButtonRow(
                    Modifier.fillMaxWidth().padding(horizontal = PhoneTheme.space4, vertical = PhoneTheme.space2).testTag("conversation-show"),
                ) {
                    val choices = listOf(false to PhoneMessages.`shellConversationEverything`(), true to PhoneMessages.`shellConversationCards`())
                    choices.forEachIndexed { index, (cardsChoice, label) ->
                        SegmentedButton(
                            selected = cardsShown == cardsChoice, onClick = { cardsShown = cardsChoice },
                            shape = SegmentedButtonDefaults.itemShape(index, choices.size),
                            colors = SegmentedButtonDefaults.colors(
                                activeContainerColor = palette.accentDim, activeContentColor = palette.text,
                                inactiveContainerColor = palette.panel, inactiveContentColor = palette.secondary,
                                activeBorderColor = palette.line, inactiveBorderColor = palette.line,
                            ),
                            icon = {},
                            modifier = Modifier.testTag(if (cardsChoice) "conversation-show-cards" else "conversation-show-everything"),
                        ) { Text(label, style = PhoneFonts.subheadline) }
                    }
                }
            }
            if (cardsShown) {
                CardsView(cards, focus, shown, openCard)
            } else {
                Everything(
                    session = session,
                    focus = focus,
                    rounds = shown,
                    searchState = searchState,
                    partial = partial,
                    more = more,
                    readingEarlier = readingEarlier,
                    read = read || turn == null,
                    busy = busy,
                    compactSearch = compactSearch,
                    outboxState = outboxState,
                    boardFresh = boardFresh,
                    canRetry = reach == PhoneReach.InReach && boardFresh && outboxState?.identityBlocked != true,
                    onRetry = { id -> outbox?.let { scope.launch { it.retry(id, session) } } },
                    onCopy = { id ->
                        outbox?.let { coordinator ->
                            scope.launch {
                                coordinator.copyToDraft(id)?.let { recovered ->
                                    onCopyToDraft?.invoke(recovered)
                                    onClose()
                                }
                            }
                        }
                    },
                    onDiscard = { id -> outbox?.let { scope.launch { it.discard(id) } } },
                    readEarlier = ::readEarlier,
                    openCard = openCard,
                )
            }
        }
    }
}

@Composable
private fun Everything(
    session: PhoneSession,
    focus: ProjectFocus,
    rounds: List<PhoneConversationRound>,
    searchState: androidx.compose.foundation.text.input.TextFieldState,
    partial: Boolean,
    more: Boolean,
    readingEarlier: Boolean,
    read: Boolean,
    busy: Boolean,
    compactSearch: Boolean,
    outboxState: OutboxState?,
    boardFresh: Boolean,
    canRetry: Boolean,
    onRetry: (String) -> Unit,
    onCopy: (String) -> Unit,
    onDiscard: (String) -> Unit,
    readEarlier: () -> Unit,
    openCard: (String) -> Unit,
) {
    val palette = LocalPalette.current
    val query = searchState.text.toString()
    val filtered = remember(rounds, query) { PhoneConversation.search(rounds, query) }
    // Oldest at the top: the newest round sits at the foot, nearest the message box.
    val oldestFirst = filtered.asReversed()
    val newestMessage = rounds.firstOrNull { it.sentAsMessage }?.id
    val state = rememberLazyListState()
    val extra = (if (partial) 1 else 0) + (if (more && !partial) 1 else 0)
    LaunchedEffect(oldestFirst.lastOrNull()?.id, query.isBlank()) {
        if (query.isBlank() && oldestFirst.isNotEmpty()) state.scrollToItem(oldestFirst.lastIndex + extra)
    }
    Column(Modifier.fillMaxWidth()) {
        Column(
            Modifier.fillMaxWidth().padding(
                horizontal = PhoneTheme.space4,
                vertical = if (compactSearch) 4.dp else PhoneTheme.space2,
            ),
            verticalArrangement = Arrangement.spacedBy(if (compactSearch) 4.dp else PhoneTheme.space2),
        ) {
            Row(
                Modifier.fillMaxWidth().heightIn(min = 48.dp)
                    .background(palette.panel, RoundedCornerShape(PhoneTheme.controlRadius))
                    .border(1.dp, palette.line, RoundedCornerShape(PhoneTheme.controlRadius))
                    .padding(start = PhoneTheme.space3, end = 4.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space2),
            ) {
                Icon(PhoneIcons.search, contentDescription = null, tint = palette.muted, modifier = Modifier.size(18.dp))
                Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                    if (query.isEmpty()) {
                        Text(stringResource(R.string.conversation_search_hint), style = PhoneFonts.callout, color = palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                    BasicTextField(
                        state = searchState,
                        textStyle = PhoneFonts.callout.copy(color = palette.text),
                        cursorBrush = SolidColor(palette.accent),
                        lineLimits = TextFieldLineLimits.SingleLine,
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("conversation-search"),
                        decorator = { inner -> Box(Modifier.heightIn(min = 48.dp), contentAlignment = Alignment.CenterStart) { inner() } },
                    )
                }
                if (query.isNotEmpty()) {
                    val clearLabel = stringResource(R.string.conversation_clear_search)
                    IconButton(
                        onClick = { searchState.clearText() },
                        modifier = Modifier.size(48.dp).testTag("conversation-clear-search")
                            .semantics { contentDescription = clearLabel },
                    ) {
                        Icon(PhoneIcons.close, contentDescription = null, tint = palette.secondary, modifier = Modifier.size(18.dp))
                    }
                }
            }
            if (query.isNotBlank()) {
                Text(
                    pluralStringResource(R.plurals.conversation_match_count, filtered.size, filtered.size, rounds.size),
                    style = PhoneFonts.caption,
                    color = palette.secondary,
                )
            }
        }
        LazyColumn(
            Modifier.weight(1f, fill = false).fillMaxWidth().testTag("conversation-scroll"), state = state,
            contentPadding = PaddingValues(
                horizontal = PhoneTheme.space5,
                vertical = if (compactSearch) PhoneTheme.space2 else PhoneTheme.space4,
            ),
            verticalArrangement = Arrangement.spacedBy(PhoneTheme.space4),
        ) {
            val pending = outboxState?.pendingFor(OutboxScope.fromProjectId(focus.focus)).orEmpty()
            if (pending.isNotEmpty() && query.isBlank()) {
                item(key = "pending-asks") {
                    PendingAsksSection(
                        hostName = session.mac.value.name,
                        pending = pending,
                        focus = focus,
                        outboxState = outboxState,
                        boardFresh = boardFresh,
                        canRetry = canRetry,
                        onRetry = onRetry,
                        onCopy = onCopy,
                        onDiscard = onDiscard,
                    )
                }
            }
            if (partial) item {
                Text(PhoneMessages.`shellConversationPartial`(), style = PhoneFonts.caption, color = palette.muted, textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().testTag("conversation-partial"))
            }
            if (more && !partial) item {
                val shape = RoundedCornerShape(PhoneTheme.controlRadius)
                Box(
                    Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(shape)
                        .border(1.dp, palette.line, shape)
                        .clickable(enabled = !readingEarlier, role = Role.Button, onClick = readEarlier)
                        .padding(horizontal = PhoneTheme.space3, vertical = PhoneTheme.space2)
                        .testTag("conversation-load-earlier"),
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        if (readingEarlier) PhoneMessages.`shellConversationReadingEarlier`() else stringResource(R.string.conversation_load_earlier),
                        style = PhoneFonts.caption,
                        color = palette.secondary,
                        textAlign = TextAlign.Center,
                    )
                }
            }
            if (query.isNotBlank() && filtered.isEmpty() && read) item {
                Column(
                    Modifier.fillMaxWidth().padding(top = if (compactSearch) PhoneTheme.space2 else PhoneTheme.space5).testTag("conversation-no-matches"),
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2),
                ) {
                    Text(stringResource(R.string.conversation_no_matches_title), style = PhoneFonts.callout, color = palette.text, textAlign = TextAlign.Center)
                    Text(stringResource(R.string.conversation_no_matches_body, rounds.size), style = PhoneFonts.caption, color = palette.muted, textAlign = TextAlign.Center)
                }
            } else if (query.isBlank() && rounds.isEmpty() && read) item {
                Text(PhoneMessages.`shellConversationEmpty`(), style = PhoneFonts.callout, color = palette.muted, textAlign = TextAlign.Center,
                    modifier = Modifier.fillMaxWidth().padding(top = PhoneTheme.space5).testTag("conversation-empty"))
            }
            itemsIndexed(oldestFirst, key = { _, round -> round.id }) { index, round ->
                RoundView(session, round, oldestFirst.getOrNull(index - 1), working = busy && round.id == newestMessage, openCard)
            }
        }
    }
}

@Composable
private fun CardsView(
    cards: List<com.orbist.kit.PhoneCard>,
    focus: ProjectFocus,
    rounds: List<PhoneConversationRound>,
    openCard: (String) -> Unit,
) {
    val palette = LocalPalette.current
    val waiting = PhoneConversation.waiting(cards, focus.focus, focus.board)
    val answered = PhoneConversation.answered(rounds, waiting.map { it.id }.toSet())
    Column(
        Modifier.fillMaxWidth().verticalScroll(rememberScrollState())
            .padding(horizontal = PhoneTheme.space5, vertical = PhoneTheme.space4).testTag("conversation-cards"),
        verticalArrangement = Arrangement.spacedBy(PhoneTheme.space5),
    ) {
        if (waiting.isEmpty() && answered.isEmpty()) {
            Text(PhoneMessages.`shellConversationNoCards`(), style = PhoneFonts.callout, color = palette.muted, textAlign = TextAlign.Center,
                modifier = Modifier.fillMaxWidth().padding(top = PhoneTheme.space5).testTag("conversation-no-cards"))
        }
        if (waiting.isNotEmpty()) Section(PhoneMessages.`shellConversationWaitingOnYou`(), "waiting") {
            for (card in waiting) {
                Tile(card.id, card.title, PhoneConversation.presentation(card), null, openCard)
                (card.value["createdAt"] as? JsonPrimitive)?.content?.toDoubleOrNull()?.let { Text(ConversationTime.whenAt(it), style = PhoneFonts.caption, color = palette.muted) }
            }
        }
        if (answered.isNotEmpty()) Section(PhoneMessages.`shellConversationAnswered`(), "answered") {
            for (done in answered) {
                Tile(done.card.id, done.card.title, done.card.presentation, done.card.taskKey, openCard)
                val act = if (done.round.kind == PhoneConversationRound.Kind.choice) PhoneMessages.`shellConversationYouChose`(`label` = done.round.you)
                else PhoneMessages.`shellConversationYouReplied`(`words` = done.round.cue)
                Text("$act · ${ConversationTime.whenAt(done.at)}", style = PhoneFonts.caption, color = palette.muted, maxLines = 2,
                    overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

@Composable
private fun Section(title: String, id: String, rows: @Composable () -> Unit) {
    val palette = LocalPalette.current
    Column(Modifier.fillMaxWidth().testTag("conversation-section-$id"), verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2)) {
        Text(title.uppercase(), style = PhoneFonts.micro, color = palette.muted, modifier = Modifier.semantics { heading() })
        rows()
    }
}

/** Day and time words for the Conversation, in the phone's own formats. */
private object ConversationTime {
    private fun date(at: Double): LocalDate = Instant.ofEpochMilli(at.toLong()).atZone(ZoneId.systemDefault()).toLocalDate()

    fun day(at: Double): String {
        val day = date(at)
        val today = LocalDate.now()
        return when (day) {
            today -> PhoneMessages.`shellConversationToday`()
            today.minusDays(1) -> PhoneMessages.`shellConversationYesterday`()
            else -> DateTimeFormatter.ofLocalizedDate(FormatStyle.FULL).withLocale(PhoneFormats.locale).format(day)
        }
    }

    fun sameDay(a: Double, b: Double): Boolean = date(a) == date(b)

    /** The time alone today; the day and the time before. */
    fun whenAt(at: Double): String = if (date(at) == LocalDate.now()) PhoneFormats.time(at) else "${day(at)} ${PhoneFormats.time(at)}"
}

/** One round as the desktop draws it: a day mark where the day changes, the time where the minute changes, a card's
 *  tile before an act on it, the captain's words in the bubble and what came back under them. */
@Composable
private fun RoundView(session: PhoneSession, round: PhoneConversationRound, before: PhoneConversationRound?, working: Boolean, openCard: (String) -> Unit) {
    val palette = LocalPalette.current
    var showsReplaced by remember(round.id) { mutableStateOf(false) }
    val newDay = round.at > 0 && (before?.let { !ConversationTime.sameDay(it.at, round.at) } ?: true)
    val newTime = round.at > 0 && (newDay || PhoneFormats.time(before?.at ?: 0.0) != PhoneFormats.time(round.at))
    Column(Modifier.fillMaxWidth().testTag("conversation-round-${round.id}"), verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2)) {
        if (newDay) {
            Row(Modifier.padding(vertical = PhoneTheme.space2).semantics { heading() }, verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space3)) {
                Box(Modifier.weight(1f).height(1.dp).background(palette.line))
                Text(ConversationTime.day(round.at), style = PhoneFonts.mono, color = palette.muted)
                Box(Modifier.weight(1f).height(1.dp).background(palette.line))
            }
        }
        if (newTime) Text(PhoneFormats.time(round.at), style = PhoneFonts.micro, color = palette.muted, textAlign = TextAlign.Center,
            modifier = Modifier.fillMaxWidth())
        round.card?.let { Tile(it.id, it.title, it.presentation, it.taskKey, openCard) }

        // A message that sent only pictures or files shows what it sent alone, as on the Mac.
        val choice = round.kind == PhoneConversationRound.Kind.choice
        val rowsOnly = !choice && round.shown.isBlank() && (round.sent != null || round.files.isNotEmpty())
        Column(Modifier.fillMaxWidth(), horizontalAlignment = Alignment.End, verticalArrangement = Arrangement.spacedBy(4.dp)) {
            if (round.through) Text(PhoneMessages.`shellLastTurnFromCommand`(`command` = "orbist-axi"), style = PhoneFonts.micro, color = palette.muted)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                if (round.takenBack) Text(PhoneMessages.`shellLastTurnReverted`(), style = PhoneFonts.caption, color = palette.muted,
                    modifier = Modifier.testTag("conversation-reverted"))
                if (!rowsOnly) SelectionContainer(Modifier.weight(1f, fill = false)) {
                    Text(
                        if (choice) PhoneMessages.`shellConversationChose`(`label` = round.you) else round.cue,
                        style = PhoneFonts.callout.copy(textDecoration = if (round.takenBack) TextDecoration.LineThrough else null),
                        color = if (round.takenBack) palette.muted else palette.text,
                        modifier = Modifier.background(palette.text.copy(alpha = if (round.takenBack) 0.04f else 0.1f), BUBBLE)
                            .padding(horizontal = 12.dp, vertical = 6.dp).testTag("conversation-you"),
                    )
                }
            }
            SentRows(session, round.sent, round.files)
            round.replaces?.let { replaced ->
                Text(
                    PhoneMessages.`shellConversationEdited`() + if (showsReplaced) " ▴" else " ▾", style = PhoneFonts.micro, color = palette.muted,
                    modifier = Modifier.clickable(role = Role.Button) { showsReplaced = !showsReplaced }.testTag("conversation-edited"),
                )
                if (showsReplaced) Text(replaced.ifBlank { PhoneMessages.`phoneComposerPictureOnly`() }, style = PhoneFonts.caption,
                    color = palette.secondary, modifier = Modifier.testTag("conversation-replaced"))
            }
        }
        val answer = round.answer
        val reply = round.reply
        when {
            answer != null -> Mate(answer.text, problem = false, crewmate = answer.who == "crewmate", working = false)
            reply != null -> Mate(reply.whole, problem = reply.problem == true, crewmate = false, working = false)
            working -> Mate(null, problem = false, crewmate = false, working = true)
        }
    }
}

@Composable
private fun Mate(words: String?, problem: Boolean, crewmate: Boolean, working: Boolean) {
    val palette = LocalPalette.current
    Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space2)) {
        if (crewmate) Text(PhoneMessages.`shellConversationCrewmate`(), style = PhoneFonts.mono, color = palette.muted)
        else Box(Modifier.padding(top = 5.dp).size(10.dp).background(if (working) palette.hot else palette.accent, CircleShape))
        SelectionContainer(Modifier.weight(1f)) {
            Text(
                words ?: PhoneMessages.`phoneComposerWorking`(), style = PhoneFonts.callout,
                color = when { words == null -> palette.muted; problem -> palette.danger; else -> palette.text },
                modifier = Modifier.testTag("conversation-words"),
            )
        }
    }
}

/** The captain's bubble, its corner nearest the box tucked in, as on the strip. */
private val BUBBLE = RoundedCornerShape(topStart = 14.dp, topEnd = 14.dp, bottomEnd = 5.dp, bottomStart = 14.dp)

/** A card the captain acted on, drawn small: its kind's chip, its title and its task's key; a press opens it on Home. */
@Composable
private fun Tile(id: String, title: String, presentation: String, taskKey: String?, open: (String) -> Unit) {
    val palette = LocalPalette.current
    val shape = RoundedCornerShape(PhoneTheme.controlRadius)
    Row(
        Modifier.fillMaxWidth().heightIn(min = 44.dp).clip(shape).border(1.dp, palette.line, shape)
            .clickable(role = Role.Button) { open(id) }.padding(horizontal = PhoneTheme.space3, vertical = PhoneTheme.space2)
            .testTag("conversation-tile-$id"),
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space2),
    ) {
        val tone: Color = when (presentation) { "decision" -> palette.accent; "attention" -> palette.danger; else -> palette.muted }
        val kind = when (presentation) {
            "decision" -> PhoneMessages.`uiCardKindDecision`()
            "attention" -> PhoneMessages.`uiCardKindAttention`()
            else -> PhoneMessages.`uiCardKindNote`()
        }
        Row(
            Modifier.border(1.dp, tone.copy(alpha = 0.4f), CircleShape).padding(horizontal = 6.dp, vertical = 2.dp),
            verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp),
        ) {
            Box(Modifier.size(6.dp).background(tone, CircleShape))
            Text(kind, style = PhoneFonts.micro, color = tone)
        }
        Text(title, style = PhoneFonts.callout, color = palette.text, maxLines = 2, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
        taskKey?.let { Text(it, style = PhoneFonts.mono, color = palette.muted) }
        Spacer(Modifier.size(0.dp))
    }
}

@Composable
private fun PendingAsksSection(
    hostName: String,
    pending: List<OutboxEntry>,
    focus: ProjectFocus,
    outboxState: OutboxState?,
    boardFresh: Boolean,
    canRetry: Boolean,
    onRetry: (String) -> Unit,
    onCopy: (String) -> Unit,
    onDiscard: (String) -> Unit,
) {
    val palette = LocalPalette.current
    var confirmingDiscardId by remember { mutableStateOf<String?>(null) }
    Column(
        Modifier.fillMaxWidth().testTag("pending-asks"),
        verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2),
    ) {
        Row(
            Modifier.fillMaxWidth(),
            horizontalArrangement = Arrangement.SpaceBetween,
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                stringResource(R.string.pending_asks_title).uppercase(),
                style = PhoneFonts.micro,
                color = palette.muted,
                modifier = Modifier.semantics { heading() },
            )
            Text(
                pluralStringResource(R.plurals.pending_asks_badge, pending.size, pending.size),
                style = PhoneFonts.micro,
                color = palette.warning,
                modifier = Modifier.testTag("pending-asks-count"),
            )
        }
        val verifiedProjectIds = when {
            boardFresh && focus.board != null -> focus.board.projects.mapTo(HashSet()) { it.id }
            outboxState != null && outboxState.lastContactAtMs != null -> outboxState.projects.mapTo(HashSet()) { it.id }
            else -> null
        }
        for (entry in pending) {
            val scopeName = when (val s = entry.scope) {
                OutboxScope.All -> PhoneMessages.`shellProjectAll`()
                OutboxScope.Global -> "Global"
                is OutboxScope.Project ->
                    focus.pills.projects.firstOrNull { it.id == s.projectId }?.name
                        ?: outboxState?.projects?.firstOrNull { it.id == s.projectId }?.name
                        ?: s.projectId
            }
            val entryStatus = entry.status
            val entryScope = entry.scope
            val projectRemoved = entryStatus is OutboxEntryStatus.Refused && (
                entryStatus.reason == OutboxRefusalReason.ProjectMissing ||
                    (entryScope is OutboxScope.Project && verifiedProjectIds != null && entryScope.projectId !in verifiedProjectIds)
                )
            val isDanger = entry.status is OutboxEntryStatus.Refused
            val statusLabel = when (val st = entry.status) {
                OutboxEntryStatus.Queued -> stringResource(R.string.pending_status_queued)
                OutboxEntryStatus.Uncertain -> stringResource(R.string.pending_status_uncertain)
                is OutboxEntryStatus.Refused -> if (st.reason == OutboxRefusalReason.HomeChanged) {
                    stringResource(R.string.pending_status_home_changed)
                } else {
                    stringResource(R.string.pending_status_refused)
                }
            }
            val reasonText = when (val st = entry.status) {
                OutboxEntryStatus.Queued -> stringResource(R.string.pending_reason_queued, hostName)
                OutboxEntryStatus.Uncertain -> stringResource(R.string.pending_reason_uncertain)
                is OutboxEntryStatus.Refused -> if (projectRemoved) {
                    stringResource(R.string.pending_copy_destination_removed, scopeName)
                } else {
                    val base = when (st.reason) {
                        OutboxRefusalReason.Expired -> stringResource(R.string.pending_reason_expired, hostName)
                        OutboxRefusalReason.Revoked -> stringResource(R.string.pending_reason_revoked)
                        OutboxRefusalReason.HomeChanged -> stringResource(R.string.pending_reason_home_changed, hostName)
                        OutboxRefusalReason.Superseded -> stringResource(R.string.pending_reason_superseded)
                        OutboxRefusalReason.Invalid -> stringResource(R.string.pending_reason_invalid)
                        OutboxRefusalReason.ProjectMissing -> stringResource(R.string.pending_reason_project_missing, hostName)
                        OutboxRefusalReason.Rejected -> stringResource(R.string.pending_reason_rejected, hostName)
                    }
                    "$base ${stringResource(R.string.pending_copy_destination_normal, scopeName)}"
                }
            }
            val shape = RoundedCornerShape(PhoneTheme.controlRadius)
            val borderColor = if (isDanger) palette.danger else palette.warning
            Column(
                Modifier.fillMaxWidth()
                    .background(palette.panel, shape)
                    .border(1.dp, borderColor.copy(alpha = 0.6f), shape)
                    .padding(PhoneTheme.space3)
                    .testTag("pending-ask-${entry.id}"),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                Row(
                    Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.SpaceBetween,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        "$statusLabel · $scopeName",
                        style = PhoneFonts.micro,
                        color = borderColor,
                    )
                    if (entry.createdAtMs > 0L) {
                        Text(
                            PhoneFormats.time(entry.createdAtMs.toDouble()),
                            style = PhoneFonts.micro,
                            color = palette.muted,
                        )
                    }
                }
                Text(entry.text, style = PhoneFonts.callout, color = palette.text)
                Text(reasonText, style = PhoneFonts.caption, color = palette.secondary, modifier = Modifier.testTag("pending-ask-reason"))
                if (confirmingDiscardId == entry.id) {
                    Column(
                        Modifier.fillMaxWidth()
                            .background(palette.danger.copy(alpha = 0.12f), RoundedCornerShape(8.dp))
                            .border(1.dp, palette.danger.copy(alpha = 0.6f), RoundedCornerShape(8.dp))
                            .padding(PhoneTheme.space2),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        Text(
                            stringResource(R.string.pending_discard_confirm, hostName),
                            style = PhoneFonts.caption,
                            color = palette.text,
                        )
                        Row(
                            Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space2, Alignment.End),
                        ) {
                            val keepLabel = stringResource(R.string.pending_discard_keep)
                            Box(
                                Modifier.heightIn(min = 48.dp)
                                    .clip(RoundedCornerShape(8.dp))
                                    .border(1.dp, palette.line, RoundedCornerShape(8.dp))
                                    .clickable(role = Role.Button) { confirmingDiscardId = null }
                                    .padding(horizontal = 12.dp)
                                    .semantics { contentDescription = keepLabel },
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(keepLabel, style = PhoneFonts.caption, color = palette.text)
                            }
                            val removeLabel = stringResource(R.string.pending_discard_remove)
                            Box(
                                Modifier.heightIn(min = 48.dp)
                                    .clip(RoundedCornerShape(8.dp))
                                    .border(1.dp, palette.danger, RoundedCornerShape(8.dp))
                                    .clickable(role = Role.Button) {
                                        confirmingDiscardId = null
                                        onDiscard(entry.id)
                                    }
                                    .padding(horizontal = 12.dp)
                                    .testTag("discard-ask-confirm")
                                    .semantics { contentDescription = removeLabel },
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(removeLabel, style = PhoneFonts.caption, color = palette.danger)
                            }
                        }
                    }
                } else {
                    Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space2, Alignment.End),
                    ) {
                        if (entry.status == OutboxEntryStatus.Uncertain && canRetry) {
                            val retryLabel = stringResource(R.string.pending_retry)
                            Box(
                                Modifier.heightIn(min = 48.dp)
                                    .clip(RoundedCornerShape(8.dp))
                                    .background(palette.accent)
                                    .clickable(role = Role.Button) { onRetry(entry.id) }
                                    .padding(horizontal = 14.dp)
                                    .testTag("retry-ask")
                                    .semantics { contentDescription = retryLabel },
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(retryLabel, style = PhoneFonts.caption, color = palette.onAccent)
                            }
                        }
                        if (entry.status is OutboxEntryStatus.Refused) {
                            val copyLabel = stringResource(R.string.pending_copy_to_draft)
                            Box(
                                Modifier.heightIn(min = 48.dp)
                                    .clip(RoundedCornerShape(8.dp))
                                    .border(1.dp, palette.line, RoundedCornerShape(8.dp))
                                    .clickable(role = Role.Button) { onCopy(entry.id) }
                                    .padding(horizontal = 12.dp)
                                    .testTag("copy-ask")
                                    .semantics { contentDescription = copyLabel },
                                contentAlignment = Alignment.Center,
                            ) {
                                Text(copyLabel, style = PhoneFonts.caption, color = palette.text)
                            }
                        }
                        val discardLabel = stringResource(R.string.pending_discard)
                        Box(
                            Modifier.heightIn(min = 48.dp)
                                .clip(RoundedCornerShape(8.dp))
                                .border(1.dp, palette.danger.copy(alpha = 0.6f), RoundedCornerShape(8.dp))
                                .clickable(role = Role.Button) { confirmingDiscardId = entry.id }
                                .padding(horizontal = 12.dp)
                                .testTag("discard-ask")
                                .semantics { contentDescription = discardLabel },
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(discardLabel, style = PhoneFonts.caption, color = palette.danger)
                        }
                    }
                }
            }
        }
    }
}

private fun CachedConversationRound.toConversationRound(): PhoneConversationRound = PhoneConversationRound(
    id = id,
    at = atMs.toDouble(),
    kind = PhoneConversationRound.Kind.message,
    you = userText,
    card = null,
    reply = replyText?.let { PhoneConversationRound.Reply(it, problem = null, eligibility = "completed", words = null, withdrawn = null) },
    answer = null,
    through = false,
    typedAsMessage = false,
    takenBack = false,
    replaces = null,
    askId = null,
    sentAt = null,
    sent = null,
    files = emptyList(),
    words = null,
)

private fun PhoneConversationRound.toCachedRound(): CachedConversationRound = CachedConversationRound(
    id = id,
    atMs = at.toLong().coerceAtLeast(0L),
    userText = words ?: you,
    replyText = reply?.whole ?: answer?.text,
)
