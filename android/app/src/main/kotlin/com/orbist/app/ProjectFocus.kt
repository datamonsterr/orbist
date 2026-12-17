package com.orbist.app

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.orbist.kit.OutboxState
import com.orbist.kit.PhoneBoard
import com.orbist.kit.PhoneCard
import com.orbist.kit.PhoneCatchUp
import com.orbist.kit.PhoneMessages
import com.orbist.kit.PhoneProjectFocus
import com.orbist.kit.PhoneReach
import com.orbist.kit.PhoneSaved
import com.orbist.kit.PhoneSession

/**
 * The phone's own project focus, picked from the Filter button (`PhoneProjectFocus`, docs/project-focus.md): it narrows
 * Tasks, Activity and Home's cards to one project. It is saved on the phone for the computer it was picked on, so a
 * relaunch opens on it; a project that leaves the board lets go by itself.
 */
class ProjectFocus(
    val board: PhoneBoard?,
    val pills: PhoneProjectFocus.Pills,
    /** The project in focus, or null for All projects. */
    val focus: String?,
    private val letThrough: PhoneProjectFocus.LetThrough,
    private val pick: (String?) -> Unit,
    private val point: (String) -> Unit,
) {
    /** The Filter button shows only while there is a choice, two projects or more. */
    val offered: Boolean get() = pills.shown
    val pill: PhoneProjectFocus.Pill? get() = pills.projects.firstOrNull { it.id == focus }
    /** The focused project's key, which every one of its tasks' keys starts with. */
    val key: String? get() = PhoneProjectFocus.key(focus, board)
    val waitingElsewhere: Int get() = PhoneProjectFocus.waitingElsewhere(pills, focus)

    fun choose(project: String?) = pick(project)

    /** A card the person pointed at from Tasks or Activity comes forward on Home without moving the focus. */
    fun letThrough(card: String) = point(card)

    /** Home's cards without those the focus holds back. */
    fun cards(cards: List<PhoneCard>): List<PhoneCard> = PhoneProjectFocus.shown(cards, focus, board, letThrough)
}

@Composable
fun rememberProjectFocus(session: PhoneSession, outboxState: OutboxState? = null): ProjectFocus {
    val context = LocalContext.current
    val saved: PhoneSaved = remember { PreferencesSaved(context) }
    val board by session.taskBoard.collectAsState()
    val mac by session.mac.collectAsState()
    val workspaceV1 by session.homeHasWorkspaceV1.collectAsState()
    var picked by rememberSaveable(session.isSample, mac.pin) {
        mutableStateOf(if (session.isSample) null else PhoneProjectFocus.saved(mac.pin, saved))
    }
    var through by remember(session.isSample, mac.pin) { mutableStateOf(PhoneProjectFocus.LetThrough()) }
    val offlinePills = remember(board, outboxState, session.isSample) {
        if (session.isSample || board != null || outboxState == null ||
            outboxState.lockedOrCorrupt || outboxState.identityBlocked ||
            outboxState.pairingId.isNullOrBlank() || outboxState.projects.isEmpty()
        ) {
            null
        } else {
            PhoneProjectFocus.Pills(
                outboxState.projects.map { PhoneProjectFocus.Pill(it.id, it.key, it.name, 0, 0, 0) },
                0, 0, 0,
            )
        }
    }
    val pills = remember(board, workspaceV1, offlinePills) {
        board?.let { PhoneProjectFocus.pills(it, acceptEmptyProjects = workspaceV1) } ?: offlinePills ?: PhoneProjectFocus.Pills.none
    }
    val focus = if (board != null) {
        PhoneProjectFocus.held(picked, board, acceptEmptyProjects = workspaceV1)
    } else {
        PhoneProjectFocus.held(picked, offlinePills)
    }
    LaunchedEffect(focus, workspaceV1) {
        session.setProjectFocus(focus)
    }
    return ProjectFocus(
        board, pills, focus, through,
        pick = { project ->
            // As on the iPhone, a card pointed at stays only until the focus changes, so All projects and back holds it again.
            if (project != picked) through = PhoneProjectFocus.LetThrough()
            picked = project
            if (!session.isSample) PhoneProjectFocus.save(project, mac.pin, saved)
        },
        point = { card -> through = through.point(card, focus) },
    )
}

/** The pill under the bar while a project is in focus: its name, × to show every project, and what waits elsewhere. */
@Composable
fun FocusRow(session: PhoneSession, focus: ProjectFocus, openFilter: () -> Unit) {
    val palette = LocalPalette.current
    val pill = focus.pill ?: return
    Row(
        Modifier.fillMaxWidth().padding(horizontal = PhoneTheme.space4, vertical = 4.dp).testTag("focus-row"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Row(
            Modifier.clip(RoundedCornerShape(18.dp)).background(palette.accentDim).border(1.dp, palette.accent, RoundedCornerShape(18.dp))
                .clickable(role = Role.Button, onClick = openFilter).padding(start = PhoneTheme.space3),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(pill.name, style = PhoneFonts.subheadline, color = palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.weight(1f, fill = false))
            IconButton(
                onClick = { focus.choose(null) },
                modifier = Modifier.size(48.dp).testTag("focus-clear").semantics { contentDescription = PhoneMessages.`shellProjectShowAll`() },
            ) { Icon(PhoneIcons.close, contentDescription = null, tint = palette.secondary, modifier = Modifier.size(14.dp)) }
        }
        val elsewhere = focus.waitingElsewhere
        if (elsewhere > 0) {
            Spacer(Modifier.width(PhoneTheme.space2))
            Text(
                PhoneMessages.`phoneFilterWaitingElsewhere`(`count` = elsewhere), style = PhoneFonts.caption, color = palette.warning,
                maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.clickable(onClick = { focus.choose(null) }).testTag("focus-elsewhere"),
            )
        }
    }
}

/**
 * Filter: All projects, then each project with what waits on you, works and stands idle in it. A pick applies at once.
 * Opened from the keys, it starts on the checked row, so the arrows move from it and Enter picks: the arrows search only
 * among the focused node's neighbours, so from the sheet itself, which holds focus otherwise, they reach no row.
 */
@Composable
fun FilterSheet(
    session: PhoneSession,
    focus: ProjectFocus,
    frosted: Boolean,
    fromKeys: Boolean,
    onClose: () -> Unit,
    home: PhoneHome? = null,
) {
    val palette = LocalPalette.current
    val context = LocalContext.current
    val checked = remember { FocusRequester() }
    val workspaceV1 by session.homeHasWorkspaceV1.collectAsState()
    val keyedAsksV1 by session.homeHasKeyedAsksV1.collectAsState()
    val access by session.access.collectAsState()
    val reach by session.reach.collectAsState()
    val catchingUp by session.catchingUp.collectAsState()
    val heardAt by session.heardAt.collectAsState()
    val mac by session.mac.collectAsState()
    val keptState = if (!session.isSample && home != null) home.kept.collectAsState().value else null
    val answeringState = if (!session.isSample && home != null) home.answering.collectAsState().value else emptyMap()
    if (!session.isSample && home != null) {
        LaunchedEffect(home) { home.lookAtOthers() }
    }
    val otherHomes = keptState?.others?.filter { it.pin != mac.pin }.orEmpty()
    val showProjects = focus.offered
    val showHomes = !session.isSample

    val connectionText = when (reach) {
        PhoneReach.InReach -> heardAt?.let { stringResource(R.string.scope_connected_at, since(context, it)) }
            ?: stringResource(R.string.scope_connected)
        PhoneReach.CatchingUp -> if (catchingUp == PhoneCatchUp.Reload) PhoneMessages.`phoneReachReadingAgain`() else PhoneMessages.`phoneReachCatchingUp`()
        PhoneReach.Reaching -> PhoneMessages.`phoneReachReaching`()
        PhoneReach.Lost -> heardAt?.let { stringResource(R.string.scope_last_contact, since(context, it)) }
            ?: PhoneMessages.`phoneReachOutOfReach`()
        PhoneReach.Removed -> PhoneMessages.`phoneReachOutOfReach`()
    }
    val capabilityText = when {
        reach != PhoneReach.InReach && !workspaceV1 && !keyedAsksV1 -> null
        access != "full" -> stringResource(R.string.filter_home_cap_read_only)
        workspaceV1 && keyedAsksV1 -> stringResource(R.string.filter_home_cap_tasks_and_queued)
        workspaceV1 -> stringResource(R.string.filter_home_cap_tasks_live_only)
        else -> stringResource(R.string.filter_home_cap_legacy)
    }
    val currentHomeSubtitle = if (capabilityText != null) "$connectionText · $capabilityText" else connectionText

    @Composable
    fun ProjectSection() {
        val pills = focus.pills
        val allCounts = counts(pills.waiting, pills.working, pills.idle)
        val allSubtitle = if (workspaceV1) "$allCounts · ${stringResource(R.string.filter_all_asks_global)}" else allCounts
        Text(PhoneMessages.`phoneFilterProject`(), style = PhoneFonts.callout, color = palette.secondary)
        FilterChoice(PhoneMessages.`shellProjectAll`(), allSubtitle, focus.focus == null, "filter-all", checked) {
            focus.choose(null); onClose()
        }
        for (pill in pills.projects) {
            FilterChoice(pill.name, counts(pill.waiting, pill.working, pill.idle), focus.focus == pill.id, "filter-${pill.id}", checked) {
                focus.choose(pill.id); onClose()
            }
        }
    }

    @Composable
    fun PairedHomeSection() {
        Text(stringResource(R.string.filter_paired_home), style = PhoneFonts.callout, color = palette.secondary)
        FilterChoice(
            name = mac.name,
            counts = currentHomeSubtitle,
            chosen = true,
            tag = "filter-home-current",
            checked = if (!showProjects) checked else null,
        ) {
            onClose()
        }
        otherHomes.forEachIndexed { index, other ->
            val reachWords = when (answeringState[other.pin]) {
                true -> PhoneMessages.`phoneComputerAnswers`()
                false -> PhoneMessages.`phoneComputerNotAnswering`()
                null -> PhoneMessages.`phoneComputerLooking`()
            }
            val pin = other.pin
            FilterChoice(
                name = other.name,
                counts = reachWords,
                chosen = false,
                tag = "filter-home-other-$index",
                checked = null,
            ) {
                onClose()
                home?.show(pin)
            }
        }
    }

    PhoneSheet(frosted, onClose, tall = true) {
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = PhoneTheme.space4)
                .padding(bottom = PhoneTheme.space5).testTag("filter-sheet"),
            verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2),
        ) {
            Row(
                Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Text(PhoneMessages.`phoneFilterTitle`(), style = PhoneFonts.title, color = palette.text)
                TextButton(
                    onClick = onClose,
                    modifier = Modifier.heightIn(min = 48.dp).testTag("filter-done"),
                ) {
                    Text(stringResource(R.string.filter_done), style = PhoneFonts.callout, color = palette.accent)
                }
            }
            BoxWithConstraints(Modifier.fillMaxWidth()) {
                val twoColumns = showProjects && showHomes && maxWidth >= 480.dp
                if (twoColumns) {
                    Row(
                        Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space3),
                        verticalAlignment = Alignment.Top,
                    ) {
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2)) {
                            ProjectSection()
                        }
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2)) {
                            PairedHomeSection()
                        }
                    }
                } else {
                    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2)) {
                        if (showProjects) ProjectSection()
                        if (showHomes) PairedHomeSection()
                    }
                }
                val window = LocalWindowInfo.current
                if (fromKeys) {
                    LaunchedEffect(checked, showProjects, window.isWindowFocused) {
                        runCatching { checked.requestFocus() }
                    }
                }
            }
        }
    }
}

private fun counts(waiting: Int, working: Int, idle: Int): String =
    PhoneMessages.`phoneFilterCounts`(`waiting` = waiting.toString(), `working` = working.toString(), `idle` = idle.toString())

/** One row of Filter; the chosen row carries `checked`, the requester the sheet opens on. */
@Composable
private fun FilterChoice(name: String, counts: String, chosen: Boolean, tag: String, checked: FocusRequester?, pick: () -> Unit) {
    val palette = LocalPalette.current
    val shape = RoundedCornerShape(PhoneTheme.controlRadius)
    Row(
        Modifier.fillMaxWidth().heightIn(min = 48.dp).clip(shape).background(if (chosen) palette.accentDim else palette.raised)
            .border(1.dp, if (chosen) palette.accent else palette.line, shape)
            .then(if (chosen && checked != null) Modifier.focusRequester(checked) else Modifier)
            // A row keeps focus under touch: a swipe on a sheet the keys opened would otherwise take it from the row and
            // leave nothing in the sheet focused, and Escape would reach no one.
            .focusProperties { canFocus = true }
            .clickable(role = Role.RadioButton, onClick = pick).semantics { selected = chosen }
            .padding(PhoneTheme.space3).testTag(tag),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Text(name, style = PhoneFonts.body, color = palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Text(counts, style = PhoneFonts.caption, color = palette.secondary)
        }
        if (chosen) Icon(PhoneIcons.check, contentDescription = null, tint = palette.accent, modifier = Modifier.size(18.dp))
    }
}
