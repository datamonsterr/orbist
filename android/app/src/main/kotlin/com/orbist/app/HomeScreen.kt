package com.orbist.app

import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.graphics.RectF
import android.os.Build
import android.text.format.DateFormat
import android.text.format.DateUtils
import android.view.HapticFeedbackConstants
import android.view.WindowManager
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.isImeVisible
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.safeDrawingPadding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.layout.wrapContentHeight
import androidx.compose.foundation.pager.HorizontalPager
import androidx.compose.foundation.pager.PagerDefaults
import androidx.compose.foundation.pager.rememberPagerState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.semantics.testTagsAsResourceId
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.layout.LayoutCoordinates
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.onPlaced
import androidx.compose.ui.layout.positionInParent
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalSoftwareKeyboardController
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.platform.LocalWindowInfo
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusProperties
import androidx.compose.ui.focus.onFocusChanged
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import com.orbist.kit.PhoneCard
import com.orbist.kit.PhoneCardDeparture
import com.orbist.kit.PhoneCardDrafts
import com.orbist.kit.PhoneCardFile
import com.orbist.kit.PhoneCardPlace
import com.orbist.kit.PhoneCardRequest
import com.orbist.kit.PhoneCatchUp
import com.orbist.kit.PhoneDraftSync
import com.orbist.kit.PhoneError
import com.orbist.kit.PhoneIntent
import com.orbist.kit.PhoneJson
import com.orbist.kit.PhoneRequest
import com.orbist.kit.PhoneMessages
import com.orbist.kit.PhoneNewWalk
import com.orbist.kit.PhoneReach
import com.orbist.kit.PhoneSentFile
import com.orbist.kit.PhoneSentLine
import com.orbist.kit.PhoneSentPictures
import com.orbist.kit.PhoneSecretAsk
import com.orbist.kit.PhoneSecretBring
import com.orbist.kit.PhoneSecrets
import com.orbist.kit.PhoneSession
import com.orbist.kit.PhoneStandby
import com.orbist.kit.PhoneTyping
import com.orbist.kit.secretsHome
import com.orbist.kit.flag
import com.orbist.kit.get
import com.orbist.kit.list
import com.orbist.kit.numeric
import com.orbist.kit.text
import dev.chrisbanes.haze.HazeState
import dev.chrisbanes.haze.hazeSource
import com.orbist.app.scene.CharacterReactions
import com.orbist.app.scene.CrewSceneHost
import com.orbist.app.scene.CrewStage
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.ensureActive
import kotlinx.coroutines.flow.filterNotNull
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlin.math.abs
import kotlin.math.ceil
import kotlin.math.floor
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.util.concurrent.atomic.AtomicReference

/** Home once a computer is joined: the workspace, in the plain look the screen tests draw. */
@Composable
fun HomeScreen(home: PhoneHome, session: PhoneSession) = PhoneWorkspace(home, session, appearance = null)

/**
 * Home's stage: the row of cards the stage's rule keeps, or the crew when it keeps none. `bodies` holds each kept body's height in pixels, which the
 * workspace reads to keep the frost only while every one fits the GPU's largest texture (`PhoneGpu`). `pagerKeys` is how
 * the workspace's Ctrl+Shift+] and Ctrl+Shift+[ reach the row, and `keeper` holds the row's bodies while another tab
 * shows. `inView` hears the card the row shows, and null while no row shows, for the message box to name.
 */
@Composable
fun HomeStage(
    session: PhoneSession, stage: List<PhoneCard>, bodies: MutableMap<String, Int>, scene: CrewSceneHost, focus: String?, modifier: Modifier,
    panels: PanelsModel? = null, pagerKeys: PagerKeys? = null, frosted: Boolean = false, openTask: (String) -> Unit = {},
    keeper: CardBodyKeeper? = null, onHidePast: () -> Unit,
    /** Which card's field holds the focus, written by the shown card's page. */
    typing: CardTyping? = null,
    /** The pager steps aside, as while the keyboard is up for a card's field or on a phone on its side. */
    pagerAside: Boolean = false,
    /**
     * The shown card drops the 8 dp above and under it, as on a phone on its side with the keyboard up, where the strip
     * above the keyboard holds no more than a three-line reply.
     */
    snug: Boolean = false,
    inView: (PhoneCard?) -> Unit = {},
) {
    val view = LocalView.current
    LaunchedEffect(session) {
        session.taps.collect {
            view.performHapticFeedback(if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.VIRTUAL_KEY)
        }
    }
    // An empty stage is the crew's: the scene draws under the whole window and this frame lines it up (`CrewStage`).
    if (stage.isEmpty()) CrewStage(session, scene, focus, modifier.fillMaxWidth(), frosted, openTask) else CardRow(session, stage, focus, bodies, modifier, panels, pagerKeys, keeper, typing, pagerAside, snug, inView, onHidePast)
}

/** The stage's rule: cards awaiting their author leave it unless sent back, and cards put aside wait on their task's row. */
fun onStage(cards: List<PhoneCard>): List<PhoneCard> =
    cards.filter { (it.awaiting == null || it.sentBackAt != null) && !it.minimized && !it.isPast }

internal val TOP_BAR = 56.dp

/** Frosted surfaces need Android 12 and window blur on; Battery Saver and the developer option turn it off. */
@Composable
internal fun rememberFrost(): Boolean {
    val context = LocalContext.current
    if (Build.VERSION.SDK_INT < 31) return false
    val windows = context.getSystemService(WindowManager::class.java)
    var on by remember { mutableStateOf(windows.isCrossWindowBlurEnabled) }
    DisposableEffect(windows) {
        val listener = java.util.function.Consumer<Boolean> { on = it }
        windows.addCrossWindowBlurEnabledListener(context.mainExecutor, listener)
        onDispose { windows.removeCrossWindowBlurEnabledListener(listener) }
    }
    return on
}

/**
 * The line under the bar: nothing in reach, the catching-up words while what was missed is read, Reaching while the phone
 * reaches, and Out of reach with its dot and since time. A press while out of reach opens Your computer.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun ScopeStatusLine(session: PhoneSession, focus: ProjectFocus, onPress: () -> Unit) {
    val palette = LocalPalette.current
    val context = LocalContext.current
    val mac by session.mac.collectAsState()
    val heardAt by session.heardAt.collectAsState()
    val scopeName = focus.pill?.name ?: PhoneMessages.`shellProjectAll`()
    val status = heardAt?.let {
        stringResource(R.string.scope_connected_at, since(context, it))
    } ?: stringResource(R.string.scope_connected)
    FlowRow(
        Modifier.fillMaxWidth().heightIn(min = 28.dp).semantics(mergeDescendants = true) {}
            .padding(horizontal = PhoneTheme.space4, vertical = 2.dp).testTag("scope-line"),
        horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space3, Alignment.CenterHorizontally),
        verticalArrangement = Arrangement.Center,
        itemVerticalAlignment = Alignment.CenterVertically,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
            Box(Modifier.size(7.dp).background(palette.accent, CircleShape))
            Text("${mac.name} · $scopeName", style = PhoneFonts.micro, color = palette.secondary, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        Text(status, style = PhoneFonts.micro, color = palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

@Composable
internal fun ReachLine(session: PhoneSession, reach: PhoneReach, onPress: () -> Unit) {
    val palette = LocalPalette.current
    val context = LocalContext.current
    val catchingUp by session.catchingUp.collectAsState()
    val heardAt by session.heardAt.collectAsState()
    val words = when (reach) {
        PhoneReach.InReach, PhoneReach.Removed -> return
        PhoneReach.CatchingUp ->
            if (catchingUp == PhoneCatchUp.Reload) PhoneMessages.`phoneReachReadingAgain`() else PhoneMessages.`phoneReachCatchingUp`()
        PhoneReach.Reaching -> PhoneMessages.`phoneReachReaching`()
        PhoneReach.Lost -> heardAt?.let {
            PhoneMessages.`phoneReachLineSince`(`reach` = PhoneMessages.`phoneReachOutOfReach`(), `time` = since(context, it))
        } ?: PhoneMessages.`phoneReachOutOfReach`()
    }
    Row(
        Modifier.fillMaxWidth().heightIn(min = 32.dp).clickable(enabled = reach == PhoneReach.Lost, onClick = onPress)
            .padding(horizontal = PhoneTheme.space4).testTag("reach-line"),
        horizontalArrangement = Arrangement.Center, verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(7.dp).background(if (reach == PhoneReach.Lost) palette.warning else palette.idle, CircleShape))
        Spacer(Modifier.size(PhoneTheme.space2))
        Text(words, style = PhoneFonts.micro, color = palette.secondary)
    }
}

/**
 * The sample says so on the line under the bar, on every tab, with Leave the sample beside it, so leaving is one press;
 * on a narrow window the button goes under the words.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun SampleLine(onLeave: () -> Unit) {
    val palette = LocalPalette.current
    FlowRow(
        Modifier.fillMaxWidth().padding(horizontal = PhoneTheme.space4).testTag("sample-line"),
        horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space3, Alignment.CenterHorizontally),
        verticalArrangement = Arrangement.Center,
        itemVerticalAlignment = Alignment.CenterVertically,
    ) {
        Text(PhoneMessages.`phoneSampleBand`(), style = PhoneFonts.micro, color = palette.secondary, textAlign = TextAlign.Center)
        Text(
            PhoneMessages.`phoneSampleLeave`(), style = PhoneFonts.micro, color = palette.accent,
            modifier = Modifier.heightIn(min = 48.dp).clip(RoundedCornerShape(PhoneTheme.controlRadius))
                .clickable(role = Role.Button, onClick = onLeave).padding(horizontal = PhoneTheme.space2, vertical = PhoneTheme.space3)
                .wrapContentHeight(Alignment.CenterVertically).testTag("leave-sample"),
        )
    }
}

/** The last-heard time, with its day when that was not today. */
internal fun since(context: Context, at: Long): String {
    val time = DateFormat.getTimeFormat(context).format(java.util.Date(at))
    return if (DateUtils.isToday(at)) time else DateUtils.formatDateTime(context, at, DateUtils.FORMAT_SHOW_DATE or DateUtils.FORMAT_ABBREV_MONTH) + " " + time
}

/**
 * The way the workspace's pager chords reach Home's card row, as the iPhone's `PhonePagerKeys` anchor does: the row sets
 * `turn` while it is on screen and clears it as it leaves, so a chord finds nothing to turn while no row shows.
 */
class PagerKeys {
    /** Turns the row one card, 1 forward or -1 back. */
    var turn: ((Int) -> Unit)? = null
}

/**
 * Home's row of cards: one card shown, the previous and next cards' edges at its sides, and a pager under it, which steps
 * aside while `pagerAside` holds. A card keeps its body only while it is the one shown or, where the phone's memory class
 * allows, one of its neighbours; the pager composes the neighbours whose edges show either way, so the cap is held here,
 * not by the pager.
 */
@Composable
private fun CardRow(
    session: PhoneSession, stage: List<PhoneCard>, project: String?, bodies: MutableMap<String, Int>, modifier: Modifier, panels: PanelsModel?, pagerKeys: PagerKeys?, keeper: CardBodyKeeper?,
    typing: CardTyping?, pagerAside: Boolean, snug: Boolean, inView: (PhoneCard?) -> Unit, onHidePast: () -> Unit,
) {
    val palette = LocalPalette.current
    val context = LocalContext.current
    val shown by session.shownCard.collectAsState()
    val neighbours = remember {
        // A phone with less memory for the app keeps only the card shown; one with more keeps its neighbours drawn too.
        if (context.getSystemService(ActivityManager::class.java).memoryClass >= 192) 1 else 0
    }
    val pager = rememberPagerState { stage.size }
    val scope = rememberCoroutineScope()
    // The chevrons and the pager chords go round past either end, as the desktop's card arrows do (docs/keyboard.md).
    fun turn(by: Int) {
        val count = pager.pageCount
        if (count > 1) scope.launch { pager.animateScrollToPage((pager.currentPage + by + count) % count) }
    }
    DisposableEffect(pagerKeys) {
        val mine: (Int) -> Unit = { by -> turn(by) }
        pagerKeys?.turn = mine
        // A row composed in the window's other layout may have set its own turn before this one leaves.
        onDispose { if (pagerKeys != null && pagerKeys.turn === mine) pagerKeys.turn = null }
    }
    // A card brought back at the tap joins the stage a moment after it is shown, so its arrival turns the pager too.
    val shownOnStage = shown?.let { s -> stage.any { it.id == s.card } } == true
    LaunchedEffect(shown, shownOnStage) {
        val index = stage.indexOfFirst { it.id == shown?.card }
        if (index < 0) return@LaunchedEffect
        // Another scroll of the row cancels this animation, even before its first frame, as can happen while the window
        // comes back for an alert's tap; the row still ends on the card asked for. The effect's own cancellation rethrows.
        try { pager.animateScrollToPage(index) } catch (interrupted: CancellationException) { ensureActive() }
        if (pager.currentPage != index) pager.scrollToPage(index)
    }
    // A past card stands alone in the row; once it is hidden the row turns back to the card it covered.
    val alone = stage.singleOrNull()?.isPast == true
    val rowCards by rememberUpdatedState(stage)
    val covered = remember { arrayOf<String?>(null) }
    LaunchedEffect(alone) {
        if (alone) return@LaunchedEffect
        rowCards.indexOfFirst { it.id == covered[0] }.takeIf { it >= 0 }?.let { pager.scrollToPage(it) }
        snapshotFlow { pager.currentPage }.collect { covered[0] = rowCards.getOrNull(it)?.id }
    }
    // Only the shown panel card runs a page; one paged away from is born again from its kept place when it shows again.
    LaunchedEffect(pager.currentPage, stage) { panels?.shownCard = stage.getOrNull(pager.currentPage)?.panelEntryId }
    // "N new" (`PhoneNewWalk`): a card is new until its sighting goes, or, for a panel's card, until it first shows.
    var walk by remember { mutableStateOf(PhoneNewWalk()) }
    val isNew: (PhoneCard) -> Boolean = { card -> card.panelEntryId?.let { panels?.isNew(it) == true } ?: !card.currentUpdateSeen }
    // The card that comes up when the shown one leaves the row, by the Mac's rule (`PhoneCardDeparture`). It is read in the
    // composition that first lacks the shown card, against the row the last one kept, and the pager takes it at its next
    // measure, so the card that slid into the shown one's place never draws in front, nor counts as read.
    val ids = stage.map { it.id }
    val before = remember { RowBefore() }
    var departing = false
    before.shown?.takeIf { it !in ids }?.let { left ->
        val up = PhoneCardDeparture.comesUp(left, before.ids, ids) { id -> stage.firstOrNull { it.id == id }?.let(isNew) == true }
        val index = up?.let(ids::indexOf) ?: -1
        if (index >= 0 && index != pager.currentPage) { pager.requestScrollToPage(index); departing = true }
    }
    SideEffect { before.ids = ids; before.shown = stage.getOrNull(pager.currentPage)?.id }
    val current = stage.getOrNull(pager.currentPage)
    fun showNew() {
        val press = walk.press(stage, current, isNew) ?: return
        walk = press.walk
        val index = stage.indexOfFirst { it.id == press.card.id }
        if (index >= 0) scope.launch { pager.animateScrollToPage(index) }
    }
    DisposableEffect(current) {
        inView(current)
        onDispose { inView(null) }
    }
    // The row keeps the bodies around the page it is on and around the card shown, which a row back from another tab
    // turns to from its first page; every other parked body closes.
    val shownIndex = stage.indexOfFirst { it.id == shown?.card }
    SideEffect {
        val kept = stage.indices.filter { abs(it - pager.currentPage) <= neighbours || (shownIndex >= 0 && abs(it - shownIndex) <= neighbours) }
        keeper?.keep(only = kept.map { stage[it].id }.toSet())
    }
    Column(modifier.fillMaxWidth(), horizontalAlignment = Alignment.CenterHorizontally) {
        HorizontalPager(
            state = pager,
            key = { stage[it].id },
            contentPadding = androidx.compose.foundation.layout.PaddingValues(horizontal = 16.dp),
            pageSpacing = 8.dp,
            beyondViewportPageCount = neighbours,
            flingBehavior = PagerDefaults.flingBehavior(pager),
            modifier = Modifier.weight(1f).widthIn(max = 576.dp).testTag("card-row"),
        ) { index ->
            val card = stage[index]
            key(card.id) {
                // A panel's card is drawn by its panel's card view, and only while it is the card shown.
                if (card.panelEntryId != null && panels != null) PanelCardPage(panels, card.id, shown = pager.currentPage == index)
                else CardPage(
                    session, card, project, shown = pager.currentPage == index, keepsBody = abs(pager.currentPage - index) <= neighbours, bodies, keeper, typing, snug,
                    atRest = !departing && pager.settledPage == index && !pager.isScrollInProgress, onRead = { walk = walk.reading(card) }, onHidePast = onHidePast,
                )
            }
        }
        if (stage.size > 1 && !pagerAside) {
            // "N new" sits beside the chevrons, outside their centred group, so they never move under a finger as it comes and goes.
            Row(Modifier.fillMaxWidth().height(48.dp), verticalAlignment = Alignment.CenterVertically) {
                Spacer(Modifier.weight(1f))
                Row(Modifier.fillMaxHeight().testTag("card-pager"), verticalAlignment = Alignment.CenterVertically) {
                    IconButton(onClick = { turn(-1) }) {
                        Icon(PhoneIcons.chevronLeft, contentDescription = null, tint = palette.secondary, modifier = Modifier.size(18.dp))
                    }
                    Text(
                        PhoneMessages.`phoneCardsPagerPosition`(`position` = (pager.currentPage + 1).toString(), `total` = stage.size.toString()),
                        style = PhoneFonts.mono, color = palette.secondary,
                    )
                    IconButton(onClick = { turn(1) }) {
                        Icon(PhoneIcons.chevronRight, contentDescription = null, tint = palette.secondary, modifier = Modifier.size(18.dp))
                    }
                }
                Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                    if (walk.unshown(stage, current, isNew).isNotEmpty()) NewCards(walk.fresh(stage, current, isNew).size, ::showNew)
                }
            }
        }
    }
}

/** The row and its shown card as the last composition of Home's row left them, which no composition reads as state. */
private class RowBefore {
    var ids: List<String> = emptyList()
    var shown: String? = null
}

/**
 * "N new" beside the pager: the count of new cards besides the shown one, in the stack's badge look, as a press that shows
 * the next one (`PhoneNewWalk`). Its words are read whole, so a screen reader says the count rather than spelling it.
 */
@Composable
private fun NewCards(count: Int, onPress: () -> Unit) {
    val palette = LocalPalette.current
    val words = PhoneMessages.`uiCardStackNew`(`count` = count)
    Box(
        Modifier.testTag("card-new").heightIn(min = 48.dp).clip(RoundedCornerShape(PhoneTheme.controlRadius))
            .clickable(role = Role.Button, onClick = onPress)
            // A pressable node with a description and children of its own hands the description to a stand-in child,
            // away from its tag. Clearing the label's own words keeps the tag, the press and the words on one node,
            // which a test finds and a screen reader reads once. It sits inside the press, which it would clear.
            .clearAndSetSemantics { contentDescription = words }
            .padding(horizontal = PhoneTheme.space2),
        contentAlignment = Alignment.Center,
    ) {
        Text(
            words.uppercase(), style = PhoneFonts.micro, fontWeight = FontWeight.Medium, color = palette.accent, maxLines = 1, softWrap = false,
            modifier = Modifier.background(palette.accentDim, RoundedCornerShape(6.dp)).padding(horizontal = PhoneTheme.space2, vertical = 3.dp),
        )
    }
}

/**
 * One card: the Mac's raised surface with its head, its body in a sandboxed WebView, its choices, the reply row and the
 * thread. A choice, a reply and putting the card aside show at the tap; a refusal takes them back with the computer's words.
 *
 * While its reply or a text box in its body holds the keyboard, the shown card tells `typing`, and its scroller brings
 * the box into the room it shows with 16 dp under it (`PhoneTyping`), following the box as it grows and the room as the
 * keyboard and the parts stepping aside move it.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun CardPage(
    session: PhoneSession, card: PhoneCard, project: String?, shown: Boolean, keepsBody: Boolean, bodies: MutableMap<String, Int>, keeper: CardBodyKeeper?, typing: CardTyping?, snug: Boolean,
    atRest: Boolean = shown, onRead: () -> Unit = {}, onHidePast: () -> Unit,
) {
    val palette = LocalPalette.current
    val dark = LocalDark.current
    val colorTheme = LocalColorTheme.current
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val drafts: PhoneCardDrafts = session.drafts
    val words by drafts.words.collectAsState()
    val threads by session.threads.collectAsState()
    var height by remember { mutableIntStateOf(0) }
    var reading by remember { mutableStateOf<JsonElement?>(null) }
    var busy by remember { mutableStateOf(false) }
    // A picture, diagram, recording or proof log the body asked to open.
    var presentation by remember { mutableStateOf<JsonElement?>(null) }
    // A part of the body, such as the map, opened live in its cover where it stood; the body it hands its place back to.
    var expansion by rememberSaveable(stateSaver = CardPlaceSaver) { mutableStateOf<PhoneCardPlace?>(null) }
    val drawnBody = remember { AtomicReference<CardBody?>() }
    val density = LocalDensity.current.density
    // The body's height reaches Home's frost in the same change that grows the WebView, so no frame draws a body
    // taller than the GPU's largest texture under the frost.
    // The body view that drew, while the card still holds it: a body built again, or put down and built later, draws again
    // before the card counts as drawn.
    var drewBody by remember { mutableStateOf<CardBody?>(null) }
    val bodyDrawn: (Int) -> Unit = { bodies[card.id] = (it * density).toInt(); height = it }
    // The version whose body stopped answering while shown, as the iPhone keeps a body by its offer: the card shows that it
    // stopped, with Retry, until Retry or a new version of the card, and its choices send the last saved answers until then.
    var retries by remember { mutableIntStateOf(0) }
    val version = listOf(card.offerId ?: card.body, card.isPast, retries)
    var stoppedVersion by remember { mutableStateOf<List<Any?>?>(null) }
    val stopped = stoppedVersion == version
    // The choices row keeps the press it was given while its own inputs stay the same, and a stop changes none of them, so a
    // press reads whether the body stopped now; otherwise it sends a stopped card's saved answers as a fresh reading.
    val stoppedNow by rememberUpdatedState(stopped)
    val drawsBody = keepsBody && CardBody.supported && !stopped
    // Whether the page still keeps its body as the body is let go: a page that leaves with Home parks it, one that stops
    // keeping it closes it, a body that stopped answering included.
    val keeps by rememberUpdatedState(drawsBody)
    DisposableEffect(card.id, drawsBody) {
        if (drawsBody) bodies[card.id] = (height * density).toInt() else bodies.remove(card.id)
        onDispose { bodies.remove(card.id) }
    }
    val bodyRead: (JsonElement) -> Unit = { reading = it }
    val scroll = rememberScrollState()
    // Where the body starts in the scroller's content, in pixels, as last placed.
    val bodyTop = remember { floatArrayOf(0f) }
    // The question a step went to, brought to the middle of the scroller's room, or to its top when taller than the room,
    // as the iPhone's `CardBodyView.reveal` does.
    val showQuestion: (Double, Double) -> Unit = remember(scroll) {
        { top, tall ->
            val room = scroll.viewportSize
            if (room > 0) {
                val box = bodyTop[0] + top * density
                val height = tall * density
                val move = if (height <= room) box + height / 2 - (scroll.value + room / 2.0) else box - scroll.value
                val target = (scroll.value + move).toInt().coerceIn(0, scroll.maxValue)
                if (target != scroll.value) scope.launch { scroll.animateScrollTo(target) }
            }
        }
    }
    fun stepQuestion(step: Int, unpicked: Boolean, keyboard: Boolean) { drawnBody.get()?.question(step, unpicked, keyboard) }
    // The shown card takes Ctrl+J and Ctrl+Shift+J while its body has a question to step to.
    if (shown && drawsBody && CardAnswers.counts(card, reading) && CardAnswers.steps(reading) > 0) {
        DisposableEffect(card.id) {
            val owner = Any()
            CardQuestionKeys.hold(owner) { stepQuestion(it, unpicked = false, keyboard = true) }
            onDispose { CardQuestionKeys.release(owner) }
        }
    }
    // The body is built once for its offer, so its presses read whether the card is at the front now.
    val front by rememberUpdatedState(shown)
    val opens: (JsonElement) -> Unit = { if (front) presentation = it }
    val expands: (PhoneCardPlace) -> Unit = { if (front) expansion = it }
    val reply = words[card.id].orEmpty()
    val refusal by session.changesOff.collectAsState()
    // Orbist's own Secrets cards: a use this phone may allow, an ask's masked fields and a bring's tick rows.
    val secrets = LocalSecrets.current
    secrets?.approvals?.collectAsState()?.value
    secrets?.key?.collectAsState()?.value
    val computer = session.mac.collectAsState().value.name
    val ask = remember(card) { if (card.isPast) null else PhoneSecretAsk.of(card) }
    val bring = remember(card) { if (card.isPast) null else PhoneSecretBring.of(card) }
    var secretValues by remember(card.id) { mutableStateOf(emptyMap<String, String>()) }
    // The rows ticked now, kept with the pass they were ticked for: a card raised again carries new passes, so it
    // starts from its own offer.
    var bringTicked by remember(card.id) { mutableStateOf<Pair<String, Set<String>>?>(null) }
    val ticks = bring?.let { b -> bringTicked?.takeIf { it.first == b.pass }?.second ?: b.ticked }.orEmpty()
    // The reply to a crewmate's ask is typed only after Chat, never in a plain field beside the masked one.
    var chatting by remember(card.id) { mutableStateOf(false) }
    val queued by drafts.notes.collectAsState()
    val notes = if (card.isPast) emptyList() else queued[card.id].orEmpty()
    val takesReply = !card.isPast && (ask == null || chatting)
    val canAnnotate = takesReply && session.cardNotes && drawsBody
    val focusManager = LocalFocusManager.current
    var pointing by remember(card.lifecycleId, card.offerId) { mutableStateOf(false) }
    var pick by remember(card.lifecycleId) { mutableStateOf<JsonObject?>(null) }
    val pickNote by rememberUpdatedState<(JsonObject) -> Unit> { note ->
        if (shown && canAnnotate && pick == null && !busy) {
            pick = note
            pointing = false
        }
    }
    fun reveal(note: JsonElement, result: (String?) -> Unit) {
        drewBody?.reveal(note, result) ?: result(PhoneCardWords.unavailableNote)
    }
    val chatFocus = remember { FocusRequester() }
    var problem by remember(card.id) { mutableStateOf<String?>(null) }

    val keyboardUp = WindowInsets.isImeVisible
    var replyFocused by remember { mutableStateOf(false) }
    // The text box in the body that holds the page's focus, in the body's own dp from its top left, while the body holds
    // the window's focus.
    var bodyBox by remember { mutableStateOf<RectF?>(null) }
    val bodyFocused: (RectF?) -> Unit = { bodyBox = it }
    val typingHere = shown && (replyFocused || bodyBox != null)
    if (typing != null) DisposableEffect(typingHere) {
        if (typingHere) typing.card = card.id
        onDispose { if (typing.card == card.id) typing.card = null }
    }
    // Turning the phone makes the activity again, which drops the focus: a reply that held the keyboard as the window went
    // takes it back. The focus comes before the new window holds the window's focus: a window that gains it with no text
    // field focused has the system put the keyboard down, and a show asked before the field's input reaches the system
    // is dropped, so the keyboard is asked for a frame after the window holds the focus.
    var replyHeld by rememberSaveable { mutableStateOf(false) }
    val replyResumes = remember { replyHeld }
    SideEffect { replyHeld = replyFocused && keyboardUp }
    val window = LocalWindowInfo.current
    val softKeyboard = LocalSoftwareKeyboardController.current
    LaunchedEffect(Unit) {
        if (!replyResumes) return@LaunchedEffect
        snapshotFlow { front }.first { it }
        if (runCatching { chatFocus.requestFocus() }.isFailure) return@LaunchedEffect
        snapshotFlow { window.isWindowFocused }.first { it }
        withFrameNanos {}
        softKeyboard?.show()
    }
    // The card's content as its scroller lays it out, which the reply's and the body's places are read against.
    val content = remember { arrayOfNulls<LayoutCoordinates>(1) }
    var replyAt by remember { mutableStateOf<Rect?>(null) }
    var bodyAt by remember { mutableFloatStateOf(0f) }
    val placedIn: (LayoutCoordinates) -> Rect? = { placed -> content[0]?.takeIf { it.isAttached && placed.isAttached }?.localBoundingBoxOf(placed, clipBounds = false) }
    val typed: Rect? = when {
        !shown || !keyboardUp -> null
        replyFocused -> replyAt
        else -> bodyBox?.let { Rect(0f, bodyAt + it.top * density, 1f, bodyAt + it.bottom * density) }
    }
    val margin = with(LocalDensity.current) { PhoneTheme.space4.roundToPx() }
    val resting by rememberUpdatedState(typed)
    LaunchedEffect(typed != null) {
        if (resting == null) return@LaunchedEffect
        // Read again whenever the box moves or grows, or the room or the content's reach changes; a scroll alone changes
        // none of them, so the person's own scroll is never undone.
        snapshotFlow { resting?.let { Triple(it, scroll.viewportSize, scroll.maxValue) } }.filterNotNull().collect { (box, room, reach) ->
            if (room <= 0) return@collect
            val to = PhoneTyping.rest(floor(box.top).toInt(), ceil(box.bottom).toInt(), scroll.value, room, reach, margin)
            if (to != scroll.value) scroll.scrollTo(to)
        }
    }
    // While a box types in a card that runs past its scroller, the content runs 16 dp further, so a box at the card's
    // foot can still rest with that margin under it; a card that shows whole keeps still.
    val further = remember { intArrayOf(0) }
    val runsFurther = typed != null && scroll.maxValue - further[0] > 0
    SideEffect { further[0] = if (runsFurther) margin else 0 }
    // A reply holding the keyboard grows no taller than the card shows, scrolling its own lines past that, so it stays
    // wholly in view however many lines it holds.
    val replyRoom = with(LocalDensity.current) { if (replyFocused && typed != null && scroll.viewportSize > 0) scroll.viewportSize.toDp() else Dp.Infinity }

    val inReach = session.reach.collectAsState().value == PhoneReach.InReach
    // Its sound clip stops when the card leaves the front, ends or goes.
    LaunchedEffect(shown, card.isPast) { if (!shown || card.isPast) CardSound.stop(card.id) }
    DisposableEffect(card.id) { onDispose { CardSound.stop(card.id) } }
    // As on the iPhone, a card shown while out of reach reads its thread once the computer is back. A past card came
    // whole with its thread.
    LaunchedEffect(shown, inReach) {
        if (!shown || !inReach || card.isPast) return@LaunchedEffect
        runCatching { session.readThread(card.id) }
    }
    // A card is read once its body drew while it was shown at rest in the app in front (INF-7399): a card a press or a
    // swipe passes before it draws was never read. A phone whose WebView cannot draw a body reads the card at rest.
    // Read out of reach, it is marked seen once the computer is back, if it is still shown.
    val resumed = LocalLifecycleOwner.current.lifecycle.currentStateAsState().value.isAtLeast(Lifecycle.State.RESUMED)
    val drew = !CardBody.supported || drewBody != null
    val read = atRest && drew && resumed && !card.isPast
    val reads by rememberUpdatedState(onRead)
    LaunchedEffect(read, card.currentUpdateId) { if (read) reads() }
    LaunchedEffect(read, inReach, card.currentUpdateId) { if (read && inReach) session.markSeen(card) }

    // A stopped body's choices use its last reading, the last saved answers, and never call it fresh (docs/android.md, "Home").
    fun submission(): JsonElement = card.submission(reading, fresh = reading != null && !stoppedNow)

    /** A stopped body that gave no reading has no saved answers to send, so a choice or reply waits for Retry, as on the iPhone. */
    fun unread(): Boolean {
        if (!stoppedNow || reading != null) return false
        session.say(PhoneMessages.`phoneCardWebNotReady`(), card.id)
        return true
    }

    fun answers(): List<JsonElement> {
        val read = reading?.get("answers").list.filter { it["name"].text != PhoneCardWords.anythingElse }
            .map { if (session.homeReadsSkips || it !is JsonObject) it else JsonObject(it - "skipped") }
        return if (reply.isEmpty()) read else read + PhoneJson.obj(
            "name" to JsonPrimitive(PhoneCardWords.anythingElse), "values" to JsonArray(emptyList()),
            "changed" to JsonPrimitive(true), "written" to JsonPrimitive(reply),
        )
    }

    /** Runs one press of a Secrets card; what the computer refused stays under the choices in its words. */
    fun perform(block: suspend () -> String?) {
        busy = true; problem = null
        session.launch {
            try {
                problem = block()
            } catch (error: kotlinx.coroutines.CancellationException) {
                throw error
            } catch (error: Exception) {
                problem = error.message ?: PhoneMessages.`phoneJoinUnavailable`()
            } finally { busy = false }
        }
    }

    /** Sends what was typed with the Save button's pass in its own request, never as a card choice. */
    fun keepSecrets(ask: PhoneSecretAsk) {
        CharacterReactions.pressed(card.id)
        val values = secretValues
        perform {
            when (val outcome = ask.keep(values, session.secretsHome)) {
                PhoneSecretAsk.Outcome.Kept -> { secretValues = emptyMap(); null }
                is PhoneSecretAsk.Outcome.Refused -> outcome.words
            }
        }
    }

    /**
     * Sends the pass and the ticked rows in their own request. A bring that gives kept keys to its program goes with this
     * phone's confirmed Allow, read from the computer's answer now; a phone not set up says how and sends nothing.
     */
    fun bringSecrets(bring: PhoneSecretBring) {
        val picked = ticks
        if (picked.isEmpty()) return
        CharacterReactions.pressed(card.id)
        perform {
            var decision: JsonObject? = null
            if (secrets != null) {
                secrets.read()
                val keyed = secrets.keyBring(card.id)
                if (keyed != null) {
                    if (!secrets.allows(keyed)) {
                        return@perform PhoneSecrets.Choice.SetUpFirst.notice(computer, secrets.approvals.value?.approvers)
                            ?: PhoneMessages.`phoneCardsApprovalTurnOn`(`computer` = computer)
                    }
                    decision = secrets.bringDecision(keyed)
                }
            }
            when (val outcome = bring.bring(picked, session.secretsHome, decision)) {
                PhoneSecretBring.Outcome.Brought -> null
                is PhoneSecretBring.Outcome.Refused -> outcome.words
            }
        }
    }

    fun choose(action: JsonElement) {
        val id = action["id"].text ?: return
        if (PhoneSecrets.onComputer(action, card)) { session.say(PhoneMessages.`phoneCardsDoThisOn`(`computer` = computer), card.id); return }
        if (ask != null && PhoneSecretAsk.isKeep(action)) { keepSecrets(ask); return }
        if (bring != null && PhoneSecretBring.isBring(action)) { bringSecrets(bring); return }
        if (unread()) return
        if (action["default"].flag && card.waitsOnAnswers(reading)) {
            session.say(PhoneMessages.`phoneCardsAnswerRequiredFirst`(), card.id); return
        }
        busy = true
        val words = reply
        CharacterReactions.pressed(card.id)
        val args = listOf(JsonPrimitive(card.id), JsonPrimitive(id), JsonPrimitive("chrome"),
            PhoneJson.obj("answers" to JsonArray(answers())), submission())
        session.launch {
            try {
                if (PhoneCard.isCritique(action)) session.pressInPlace(PhoneCardRequest.`act`, args, card.id, taps = true)
                else session.change(
                    PhoneIntent.Kind.Choose(card.id, card.lifecycleId, card.offerId), PhoneCardRequest.`act`, args,
                    restore = { drafts.type(card.id, words) }, taps = true,
                )
                drafts.type(card.id, "")
            } catch (_: Exception) {
            } finally { busy = false }
        }
    }

    /** A live note's one button, Done or Got it: words in the reply go with it, as on the iPhone. */
    fun noteDone() {
        busy = true
        val words = reply
        val args = mutableListOf<JsonElement>(JsonPrimitive(card.id), submission())
        if (words.isNotEmpty()) args += PhoneJson.obj("answers" to JsonArray(listOf(PhoneJson.obj(
            "name" to JsonPrimitive(PhoneCardWords.anythingElse), "values" to JsonArray(emptyList()),
            "changed" to JsonPrimitive(true), "written" to JsonPrimitive(words),
        ))))
        CharacterReactions.pressed(card.id)
        session.launch {
            try {
                session.change(PhoneIntent.Kind.Close(card.id, card.lifecycleId, card.offerId), PhoneCardRequest.`noteDone`, args,
                    restore = { drafts.type(card.id, words) }, taps = true)
                drafts.type(card.id, "")
            } catch (_: Exception) {
            } finally { busy = false }
        }
    }

    fun send() {
        val text = reply.trim()
        if (!PhoneCard.canSendReply(text, notes.isNotEmpty()) || unread() || refusal != null) return
        if (notes.isNotEmpty() && !session.cardNotes) return
        pointing = false
        session.sendCardReply(card, reply, answers(), project, notes, submission())
    }

    fun putAside() {
        // A past card was never on the computer's stack: Hide only lets it go from this phone's Home.
        if (card.isPast) { onHidePast(); return }
        CharacterReactions.pressed(card.id)
        session.launch {
            runCatching {
                session.change(
                    PhoneIntent.Kind.PutAside(card.id, card.lifecycleId, card.offerId), PhoneCardRequest.`minimize`,
                    listOf(JsonPrimitive(card.id), JsonPrimitive(true)),
                )
            }
        }
    }

    /** A press on one of a use card's own choices: decided here, sent as the card's choice, or said where to make it. */
    fun decide(action: JsonElement, choice: PhoneSecrets.Choice) {
        val secrets = secrets ?: return
        val answers = reading?.get("answers").list
        val use = secrets.use(card.id, answers) ?: return
        when {
            choice == PhoneSecrets.Choice.SetUpFirst || choice == PhoneSecrets.Choice.OnComputer ->
                choice.notice(computer, secrets.approvals.value?.approvers)?.let { session.say(it, card.id) }
            choice == PhoneSecrets.Choice.Deny && secrets.shares(card.id) -> choose(action)
            else -> {
                CharacterReactions.pressed(card.id)
                perform {
                    when (val outcome = secrets.decide(choice, use, card.id, action["id"].text, answers)) {
                        PhoneSecrets.Outcome.Accepted -> null
                        PhoneSecrets.Outcome.StillWaiting -> PhoneMessages.`phoneCardsApprovalStillWaiting`()
                        is PhoneSecrets.Outcome.Refused -> outcome.words
                    }
                }
            }
        }
    }

    val shape = RoundedCornerShape(PhoneTheme.cardRadius)
    val shadow = PhoneTheme.cardShadows(dark).firstOrNull()
    Column(
        Modifier.fillMaxSize().padding(vertical = if (snug) 0.dp else PhoneTheme.space2)
            .shadow(shadow?.blur?.div(2) ?: 8.dp, shape, ambientColor = shadow?.color ?: palette.background, spotColor = shadow?.color ?: palette.background)
            .clip(shape).background(palette.raised).border(1.dp, palette.line, shape)
            .verticalScroll(scroll).testTag("card-${card.id}").onPlaced { content[0] = it },
    ) {
        Box(Modifier.fillMaxWidth().height(PhoneTheme.cardEdgeHeight(dark)).background(PhoneTheme.cardEdge(dark)))
        Row(Modifier.fillMaxWidth().padding(start = PhoneTheme.space4, end = PhoneTheme.space2, top = PhoneTheme.space3), verticalAlignment = Alignment.Top) {
            Column(Modifier.weight(1f).padding(top = 6.dp)) {
                if (card.isPast) PastMark()
                card.value["taskKey"].text?.let { Text(it, style = PhoneFonts.micro, color = palette.secondary) }
                Text(card.title, style = PhoneFonts.headline, color = palette.text, modifier = Modifier.testTag("card-title"))
                // A crewmate's card from an unsafe data reader: a link or request on it may be a stranger's.
                if (card.value["unsafeData"].flag) {
                    Text(PhoneMessages.`cardReaderUnsafeData`(), style = PhoneFonts.caption, color = palette.secondary,
                        modifier = Modifier.padding(top = PhoneTheme.space2).testTag("card-unsafe-data"))
                }
            }
            // The card's one leave control: it puts the card aside, waiting on its task's row, or hides a past card. A tap
            // the card's scroll or the row took still lands (`tapThroughScroll`).
            IconButton(onClick = ::putAside, enabled = refusal == null || card.isPast, modifier = Modifier.size(48.dp)
                .tapThroughScroll(enabled = refusal == null || card.isPast, onTap = ::putAside).testTag("card-aside")
                .semantics { contentDescription = if (card.isPast) PhoneCardWords.panelLeave else PhoneMessages.`phoneRecordCardAside`() }) {
                Icon(PhoneIcons.minus, contentDescription = null, tint = palette.secondary, modifier = Modifier.size(18.dp))
            }
        }
        if (card.isPast) PastEnding(card)
        if (canAnnotate) {
            Box(Modifier.padding(horizontal = PhoneTheme.space4)) {
                PhoneButton(PhoneCardWords.pointAt, chosen = pointing, enabled = !busy && drewBody != null, tag = "point-at") {
                    pointing = !pointing
                    if (pointing) focusManager.clearFocus()
                }
            }
        }
        val bodyHeight = if (height > 0) height.dp else 48.dp
        // A revision keeps the card's id, and the body is built with the card it mounts and the offer its own choices
        // send. The computer gives a card a new offer whenever anything it shows changes, so a new offer, lifecycle,
        // ending or marks build the body again; the drafts' fill carries the answers already given across.
        // A card past the cap holds its body's last height with no page, so the row keeps its place without a WebView.
        // A stopped body's notice takes its place, and Retry builds the body again from the drafts' fill.
        val bodyKey = listOf(card.offerId, card.lifecycleId, card.body, card.actions, card.isPast, card.value["changes"], dark, colorTheme, WebRenderer.generation)
        if (!keepsBody) Box(Modifier.fillMaxWidth().height(bodyHeight).testTag("card-body-held"))
        else if (stopped) CardStopped(saved = reading["of"].numeric != null, enabled = !busy) { reading = null; retries += 1 }
        else if (CardBody.supported) key(bodyKey) { AndroidView(
            modifier = Modifier.onPlaced { bodyTop[0] = it.positionInParent().y }
                .fillMaxWidth().height(bodyHeight).padding(horizontal = PhoneTheme.space4).testTag("card-body")
                .onGloballyPositioned { placed -> placedIn(placed)?.let { bodyAt = it.top } },
            factory = { viewContext ->
                // A past card's body shows the answers its closing choice sent.
                val fill = if (card.isPast) card.value["answers"] ?: JsonArray(emptyList()) else drafts.fill(card.id)
                // The body this page draws, a parked one taken back included, so its drawn signal names it.
                var made: CardBody? = null
                val events = object : CardBody.Events {
                    override fun drawn(height: Int) { bodyDrawn(height); drewBody = made }
                    override fun answers(reading: JsonElement) {
                        bodyRead(reading)
                        if (!card.isPast) reading["answers"]?.let { drafts.read(card.id, it) }
                    }
                    override fun picked(note: JsonObject) { pickNote(note) }
                    override fun draft(text: String) { drafts.type(card.id, text) }
                    override fun link(uri: android.net.Uri) { runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, uri)) } }
                    override fun notice(words: String) { session.say(words, card.id) }
                    override fun present(presentation: JsonElement) { opens(presentation) }
                    override fun sound(clip: JsonElement) {
                        if (front && !card.isPast) CardSound.play(context, card.id, clip, CardBody.assets(context, session))
                    }
                    override fun expand(place: PhoneCardPlace) { expands(place) }
                    override fun questioned(top: Double, height: Double) { showQuestion(top, height) }
                    override fun focus(box: RectF?) { bodyFocused(box) }
                    override suspend fun action(id: String, value: JsonElement): JsonElement {
                        CharacterReactions.pressed(card.id)
                        return session.change(
                            PhoneIntent.Kind.Choose(card.id, card.lifecycleId, card.offerId), PhoneCardRequest.`act`,
                            listOf(JsonPrimitive(card.id), JsonPrimitive(id), JsonPrimitive("frame"), value, submission()),
                        )
                    }
                    override fun stopped() { stoppedVersion = version }
                }
                // A body parked while another tab showed comes back as it was; its draft stayed attached while it waited.
                // Its rebind hands over what it drew at once, so `made` names it first and the card counts it as drawn.
                val parked = keeper?.take(card.id, bodyKey)
                val body = parked
                    ?: CardBody(viewContext, card, dark, colorTheme, fill, events, scope, CardBody.assets(viewContext, session), session).also { body ->
                        // Every body of a live card writes its answers to the card's draft and takes another screen's picks.
                        if (!card.isPast) body.detach = drafts.attach(card.id) { body.fill(it) }
                    }
                made = body
                parked?.rebind(events, scope)
                keeper?.drawing(card.id, body)
                drawnBody.set(body)
                body
            },
            // A card its author ended keeps its offer, so the same body stays and only stops its live reads. A body's
            // watchdog counts only while its card is at the front.
            update = {
                it.declare(card)
                it.front = front
                it.annotate(canAnnotate && shown && !busy, pointing, notes, pick)
            },
            onRelease = { body ->
                if (drewBody === body) drewBody = null
                drawnBody.compareAndSet(body, null)
                if (keeper?.park(card.id, bodyKey, body, wanted = keeps) != true) { body.detach?.invoke(); body.close() }
                bodyFocused(null)
            },
        ) }
        if (!card.isPast && CardSound.clip?.cardId == card.id) CardSoundStrip()
        // A card's files, open or past, each with Open, from its latest version (INF-9315 part 1).
        PhoneCardFile.list(card.value["files"]).takeIf { it.isNotEmpty() }?.let { CardFileRows(session, card.id, it) }
        val enabled = !busy && refusal == null
        ask?.let { SecretAskFields(it, secretValues, enabled, onValue = { field, value -> secretValues = secretValues + (field to value) }, onKeep = { keepSecrets(it) }) }
        bring?.let { b ->
            BringRows(b, ticks, bringNote(secrets, card, computer), enabled) { row ->
                bringTicked = b.pass to (if (row.id in ticks) ticks - row.id else ticks + row.id)
            }
        }
        if (card.isPast) PastCarried(session, card)
        val use = if (card.isPast) null else secrets?.use(card.id, reading?.get("answers").list)
        if (use != null && secrets != null) {
            ApprovalFoot(card, use, secrets, computer, enabled, ::decide)
        } else {
            CardChoices(
                card, reading, enabled = enabled && notes.isEmpty(), onChoose = ::choose, onNoteDone = ::noteDone,
                waiting = if (bring != null && ticks.isEmpty()) card.actions.filter(PhoneSecretBring::isBring).mapNotNull { it["id"].text }.toSet() else emptySet(),
                leading = if (ask != null && !chatting) {
                    { PhoneButton(PhoneCardWords.chat, enabled = refusal == null, tag = "card-chat") { chatting = true } }
                } else null,
                onStep = if (drawsBody) { step, unpicked -> stepQuestion(step, unpicked, keyboard = false) } else null,
            )
        }
        problem?.let {
            Text(it, style = PhoneFonts.callout, color = palette.warning,
                modifier = Modifier.padding(horizontal = PhoneTheme.space4, vertical = PhoneTheme.space2).testTag("card-error"))
        }
        if (takesReply) {
            if (notes.isNotEmpty()) {
                Text(if (session.cardNotes) PhoneMessages.shellCardNotesFirst() else PhoneCardWords.unavailableNote,
                    style = PhoneFonts.caption, color = palette.secondary, modifier = Modifier.padding(horizontal = PhoneTheme.space4))
                QueuedNotes(notes, canAnnotate && !busy, ::reveal, edit = { note ->
                    if (note in drafts.notes.value[card.id].orEmpty()) pickNote(note)
                }, remove = { note -> drafts.note(card.id, drafts.notes.value[card.id].orEmpty() - note) })
            }
            ReplyRow(
                reply, refusal, canSend = PhoneCard.canSendReply(reply.trim(), notes.isNotEmpty()) && (notes.isEmpty() || session.cardNotes),
                onType = { drafts.type(card.id, it) }, onSend = ::send, focus = chatFocus,
                onFocus = { replyFocused = it }, onPlaced = { placed -> placedIn(placed)?.let { replyAt = it } }, room = replyRoom,
            )
            if (ask != null) LaunchedEffect(Unit) { chatFocus.requestFocus() }
        }
        (if (card.isPast) card.value else threads[card.id])?.let { Thread(session, it, if (card.isPast) null else ::reveal) }
        Spacer(Modifier.height(PhoneTheme.space3 + if (runsFurther) PhoneTheme.space4 else 0.dp))
    }
    if (shown && takesReply) pick?.let { note ->
        val target = notes.firstOrNull { sameTarget(it, note) }
        val original = remember(note) { target }
        NoteEditor(note, changed = target != original, cancel = { pick = null }) { written ->
            drafts.note(card.id, drafts.notes.value[card.id].orEmpty().queuing(written))
            pick = null
        }
    }
    presentation?.let { CardPresentation(it, session) { presentation = null } }
    expansion?.let { opened ->
        CardDiagramCover(card, opened, session) { place ->
            expansion = null
            place?.let { drawnBody.get()?.handBack(it) }
        }
    }
}

/**
 * A body that stopped answering, in its place, as the iPhone draws it: the line saying so, the line saying its choices use
 * the last saved answers when the body gave any, and Retry, which builds the body again from the card's draft.
 */
@Composable
internal fun CardStopped(saved: Boolean, enabled: Boolean, onRetry: () -> Unit) {
    val palette = LocalPalette.current
    Column(
        Modifier.fillMaxWidth().padding(horizontal = PhoneTheme.space4, vertical = PhoneTheme.space2).testTag("card-stopped"),
        verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2),
    ) {
        Text(PhoneMessages.`phoneCardWebStopped`(), style = PhoneFonts.callout, color = palette.secondary)
        if (saved) Text(PhoneMessages.`phoneCardsRetryNote`(), style = PhoneFonts.caption, color = palette.secondary)
        PhoneButton(PhoneMessages.`phoneCommonRetry`(), enabled = enabled, tag = "retry-card", onClick = onRetry)
    }
}

/**
 * The card's foot: its choices, or a live note's one button, after the count of its answers when its body asks
 * questions. The default is drawn muted while the body's reading counts a required question with no answer, the same
 * rule its press checks, as on the iPhone.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
internal fun CardChoices(
    card: PhoneCard,
    reading: JsonElement?,
    enabled: Boolean,
    onChoose: (JsonElement) -> Unit,
    onNoteDone: () -> Unit,
    /** Choices that wait for something on the card first, such as Bring into Secrets for a tick. */
    waiting: Set<String> = emptySet(),
    /** A control at the row's leading end, such as an ask card's Chat. */
    leading: (@Composable () -> Unit)? = null,
    /** A step through the body's questions, which makes the count a stepper; without one the count is only words. */
    onStep: ((step: Int, unpicked: Boolean) -> Unit)? = null,
) {
    val actions = card.actions
    val noteLabel = card.value["noteDone"]["label"].text.takeIf { actions.isEmpty() && !card.isPast }
    if (actions.isEmpty() && noteLabel == null) return
    val waits = card.waitsOnAnswers(reading)
    val chosen = pastChosen(card)
    // Choices that do not fit one line wrap onto the next, each line at the trailing edge, as the iPhone's row does.
    FlowRow(
        Modifier.fillMaxWidth().padding(horizontal = PhoneTheme.space3, vertical = PhoneTheme.space2),
        horizontalArrangement = Arrangement.spacedBy(PhoneTheme.space2, Alignment.End),
    ) {
        leading?.invoke()
        // The count takes the rest of its line, so it starts the line at the leading edge and the choices after it keep the
        // trailing edge, as the iPhone's `PhoneChoiceRow.Leading` places it.
        if (actions.isNotEmpty() && CardAnswers.counts(card, reading)) CardAnswersCount(reading, onStep, Modifier.weight(1f))
        noteLabel?.let { label -> PhoneButton(label, primary = true, enabled = enabled, tag = "note-done", onClick = onNoteDone) }
        // The iPhone's footer order (`PhoneSwipeDecision.footerOrder`): quiet choices such as the app's Decline lead, and
        // the default goes last, at the trailing edge.
        for (action in actions.sortedBy { if (it["variant"].text == "ghost") 0 else if (it["default"].flag) 2 else 1 }) {
            val default = action["default"].flag
            PhoneButton(
                card.label(action) ?: PhoneMessages.`phoneCardsChooseFallback`(),
                primary = default, danger = action["danger"].flag, muted = default && waits,
                enabled = enabled && !card.isPast && action["id"].text !in waiting, tag = "card-action-${action["id"].text}",
                chosen = chosen != null && action["id"].text == chosen,
            ) { onChoose(action) }
        }
    }
}

/**
 * The reply row: one capsule with the send circle inside at its trailing edge, muted until it holds words. `onFocus` hears
 * whether the field holds the focus and `onPlaced` where the capsule lies, which the card rests while it types.
 */
@Composable
private fun ReplyRow(
    words: String, refusal: String?, canSend: Boolean, onType: (String) -> Unit, onSend: () -> Unit, focus: FocusRequester,
    onFocus: (Boolean) -> Unit, onPlaced: (LayoutCoordinates) -> Unit, room: Dp,
) {
    val palette = LocalPalette.current
    Column(Modifier.fillMaxWidth().padding(horizontal = PhoneTheme.space3)) {
        Box(Modifier.alpha(if (refusal == null) 1f else 0.5f).onGloballyPositioned(onPlaced)) {
            PhoneField(
                words, onType, PhoneMessages.`cardReplyHint`(), tag = "card-reply", enabled = refusal == null, shape = RoundedCornerShape(22.dp),
                modifier = Modifier.padding(end = 0.dp).heightIn(max = room).focusRequester(focus).onFocusChanged { onFocus(it.isFocused) },
            )
            IconButton(
                onClick = onSend, enabled = refusal == null && canSend,
                modifier = Modifier.align(Alignment.CenterEnd).size(48.dp).testTag("card-send")
                    .semantics { contentDescription = PhoneMessages.`phoneCardsSendReply`() },
            ) {
                Box(
                    Modifier.size(32.dp).background(if (canSend) palette.accent else palette.line, CircleShape),
                    contentAlignment = Alignment.Center,
                ) { Icon(PhoneIcons.send, contentDescription = null, tint = if (canSend) palette.onAccent else palette.muted, modifier = Modifier.size(16.dp)) }
            }
        }
        refusal?.let { Text(it, style = PhoneFonts.caption, color = palette.secondary, modifier = Modifier.padding(top = 4.dp).testTag("changes-off")) }
    }
}

/** The card's thread: the person's words at the trailing side, marked Sending until the computer's thread carries them. */
@Composable
private fun Thread(session: PhoneSession, thread: JsonElement, reveal: ((JsonElement, (String?) -> Unit) -> Unit)?) {
    val palette = LocalPalette.current
    val messages = thread["messages"].list
    if (messages.isEmpty()) return
    Column(Modifier.fillMaxWidth().padding(horizontal = PhoneTheme.space4, vertical = PhoneTheme.space2).testTag("card-thread")) {
        Text(PhoneMessages.`cardThreadLabel`(), style = PhoneFonts.micro, color = palette.secondary)
        for (message in messages) {
            val mine = message["who"].text == "captain"
            val notes = message["notes"].list
            if (message["text"].text == null && notes.isEmpty()) continue
            // A captain's line shows their own words, with what they sent drawn apart (`sent-pictures`, `sent-files`).
            val sent = if (mine) PhoneSentPictures.of(message["sent"]) else null
            val files = if (mine) PhoneSentFile.list(message["files"]) else emptyList()
            val text = PhoneSentLine.words(message)
            Column(Modifier.fillMaxWidth().padding(top = PhoneTheme.space2), horizontalAlignment = if (mine) Alignment.End else Alignment.Start,
                verticalArrangement = Arrangement.spacedBy(4.dp)) {
                if (text.isNotEmpty() || (sent == null && files.isEmpty() && notes.isEmpty())) Text(
                    text, style = PhoneFonts.callout, color = palette.text,
                    modifier = Modifier.widthIn(max = 420.dp)
                        .background(if (mine) palette.accentDim else palette.panel, RoundedCornerShape(PhoneTheme.controlRadius))
                        .padding(horizontal = PhoneTheme.space3, vertical = PhoneTheme.space2),
                )
                for (note in notes) {
                    var error by remember(note) { mutableStateOf<String?>(null) }
                    CardNoteRow(note, modifier = if (reveal == null) Modifier else Modifier.testTag("thread-note").heightIn(min = 48.dp)
                        .clickable { reveal(note) { error = it } })
                    error?.let { Text(it, style = PhoneFonts.caption, color = palette.warning) }
                }
                SentRows(session, sent, files)
                if (message["sending"].flag) Text(PhoneMessages.`phoneCommonSending`(), style = PhoneFonts.micro, color = palette.muted)
            }
        }
    }
}

/**
 * Your computer: the computer shown, its reach and the address reached, and Leave, or Forget while it is out of reach;
 * the other kept computers, and Add another computer.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
internal fun ComputerSheet(home: PhoneHome, session: PhoneSession, frosted: Boolean, onClose: () -> Unit) {
    PhoneSheet(frosted, onClose, onEnter = if (session.isSample) home::leaveSample else null) {
        // Tailscale in this app and Take over can together run past a short phone's screen, so the sheet scrolls.
        Column(
            Modifier.fillMaxWidth().verticalScroll(rememberScrollState()).padding(horizontal = PhoneTheme.space4)
                .padding(bottom = PhoneTheme.space5),
        ) {
            Text(PhoneMessages.`phoneComputerTitle`(), style = PhoneFonts.headline, color = LocalPalette.current.text)
            Spacer(Modifier.height(PhoneTheme.space3))
            ComputerPanel(home, session, onClose)
        }
    }
}

/**
 * The sample is not kept, so its page lists only itself, with Leave the sample as its one control. The control takes
 * focus as the page opens, so from a keyboard Enter or Space leaves at once.
 */
@Composable
private fun SamplePanel(home: PhoneHome) {
    val palette = LocalPalette.current
    val leave = remember { FocusRequester() }
    // Asked once the sheet's window is focused, since a focus asked before then is lost.
    val window = LocalWindowInfo.current
    LaunchedEffect(window.isWindowFocused) { if (window.isWindowFocused) runCatching { leave.requestFocus() } }
    Row(
        Modifier.fillMaxWidth().background(palette.raised, RoundedCornerShape(PhoneTheme.cardRadius)).border(1.dp, palette.line, RoundedCornerShape(PhoneTheme.cardRadius))
            .padding(PhoneTheme.space3).testTag("computer-row"),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(PhoneIcons.computer, contentDescription = null, tint = palette.text, modifier = Modifier.size(22.dp))
        Spacer(Modifier.size(PhoneTheme.space3))
        Column(Modifier.weight(1f)) {
            Text(PhoneMessages.`phoneSampleComputer`(), style = PhoneFonts.headline, color = palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
                modifier = Modifier.testTag("home-name"))
            Text(PhoneMessages.`phoneSampleReach`(), style = PhoneFonts.micro, color = palette.secondary)
        }
        Box(Modifier.focusRequester(leave)) {
            PhoneButton(PhoneMessages.`phoneSampleLeave`(), tag = "computer-leave-sample", onClick = home::leaveSample)
        }
    }
}

/**
 * Your computer's one list, which Settings shows too: the computer shown with its reach and address and Leave, or Forget
 * while it is out of reach, behind one question; the other kept computers, each with whether it answered the phone's
 * last look; and Add another computer last. A press on another computer shows it: the phone never switches by itself.
 * A choice there closes the sheet before it acts (`onClose`), so the computer shown next opens with no sheet over it.
 */
@Composable
internal fun ComputerPanel(home: PhoneHome, session: PhoneSession, onClose: () -> Unit) {
    if (session.isSample) { SamplePanel(home); return }
    val palette = LocalPalette.current
    val mac by session.mac.collectAsState()
    val reach by session.reach.collectAsState()
    val overTailscale by session.overTailscale.collectAsState()
    val kept by home.kept.collectAsState()
    val answering by home.answering.collectAsState()
    val lost by session.homeLost.collectAsState()
    var asking by remember { mutableStateOf(false) }
    var refused by remember { mutableStateOf<String?>(null) }
    val inReach = reach == PhoneReach.InReach
    LaunchedEffect(Unit) { home.lookAtOthers() }
    // With other computers kept the page opens with the first of them focused, so a keyboard's arrows and Enter reach the
    // list at once; asked once the sheet's window is focused, since a focus asked before then is lost.
    val first = remember { FocusRequester() }
    val window = LocalWindowInfo.current
    val others = kept.others.filter { it.pin != mac.pin }
    LaunchedEffect(window.isWindowFocused, others.isNotEmpty()) {
        if (window.isWindowFocused && others.isNotEmpty()) runCatching { first.requestFocus() }
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(PhoneTheme.space2)) {
            if (inReach) CoordinatorSettings(session)
            Row(
                Modifier.fillMaxWidth().background(palette.raised, RoundedCornerShape(PhoneTheme.cardRadius)).border(1.dp, palette.line, RoundedCornerShape(PhoneTheme.cardRadius))
                    .padding(PhoneTheme.space3).testTag("computer-row"),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Icon(PhoneIcons.computer, contentDescription = null, tint = palette.text, modifier = Modifier.size(22.dp))
                Spacer(Modifier.size(PhoneTheme.space3))
                Column(Modifier.weight(1f)) {
                    Text(mac.name, style = PhoneFonts.headline, color = palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.testTag("home-name"))
                    Text(PhoneMessages.`phoneComputerCurrentConnection`(), style = PhoneFonts.caption, color = palette.secondary)
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Box(Modifier.size(7.dp).background(if (inReach) palette.ok else palette.warning, CircleShape))
                        Spacer(Modifier.size(6.dp))
                        Text(
                            reachWords(reach, overTailscale),
                            style = PhoneFonts.micro, color = palette.text,
                        )
                        Spacer(Modifier.size(PhoneTheme.space2))
                        Text(mac.addresses.firstOrNull().orEmpty(), style = PhoneFonts.micro, color = palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                    }
                }
                PhoneButton(
                    if (inReach) PhoneMessages.`phoneComputerLeaveShort`() else PhoneMessages.`phoneComputerForgetShort`(),
                    tag = "computer-leave",
                ) { asking = true }
            }
            refused?.let { Text(it, style = PhoneFonts.callout, color = palette.warning) }
            others.forEachIndexed { index, other ->
                val words = when (answering[other.pin]) {
                    true -> PhoneMessages.`phoneComputerAnswers`()
                    false -> PhoneMessages.`phoneComputerNotAnswering`()
                    null -> PhoneMessages.`phoneComputerLooking`()
                }
                KeptRow(
                    PhoneIcons.computer, other.name, words, "kept-computer", answers = answering[other.pin] == true,
                    hint = PhoneMessages.`phoneComputerShowHint`(),
                    // A key opening the page, such as Ctrl+I, leaves the phone in touch mode, where a clickable row cannot
                    // take focus, so the first row may take it anyway and Enter shows its computer.
                    modifier = if (index == 0) Modifier.focusRequester(first).focusProperties { canFocus = true } else Modifier,
                ) { onClose(); home.show(other.pin) }
            }
            KeptRow(PhoneIcons.plus, PhoneMessages.`phoneComputerAddTitle`(), PhoneMessages.`phoneComputerAddLine`(), "add-computer") {
                onClose(); home.addAnother()
            }
            TailscaleSection(home)
            val progress by session.homeMoveProgress.collectAsState()
            if (progress.isNotEmpty()) Text(progress.joinToString("\n"))
            val outbox by remember(session) { home.outboxFlow(session) }.collectAsState(initial = null)
            outbox?.let { box ->
                val state by box.state.collectAsState()
                val returned by box.computerReturned.collectAsState()
                val actions = rememberCoroutineScope()
                var notify by remember(session) { mutableStateOf(false) }
                var failed by remember(session) { mutableStateOf(false) }
                LaunchedEffect(box, inReach, state.pairingId) { if (inReach) box.readDevices(session) }
                if (state.lost != null) Text("Lost device revocation pending")
                if (!state.identityBlocked) state.trust?.let { trust ->
                    trust.challenges.forEach { row ->
                        androidx.compose.material3.TextButton(
                            enabled = inReach,
                            onClick = { actions.launch { failed = runCatching { box.approveDevice(session, row) }.isFailure } },
                        ) { Text("Approve ${row.name} · ${row.role} · #${row.id}") }
                    }
                    if (trust.devices.isNotEmpty() && state.lost == null) {
                        Text("Alert when the computer returns")
                        androidx.compose.material3.Switch(checked = notify, onCheckedChange = { notify = it })
                        trust.devices.forEach { row ->
                            androidx.compose.material3.TextButton(onClick = {
                                actions.launch { failed = !box.revokeLost(row.id, notify) }
                            }) { Text("Revoke lost device · ${row.name}") }
                        }
                    }
                }
                if (failed) Text("Device change unavailable. Check access and try again.")
                if (returned) AlertDialog(
                    onDismissRequest = { box.computerReturned.value = false },
                    title = { Text("Computer back online") },
                    confirmButton = { androidx.compose.material3.TextButton(onClick = { box.computerReturned.value = false }) { Text("OK") } },
                )
            }
            // While the home is out of reach, a computer that keeps a copy can take over. It stays through a reopen's
            // Reaching, as the screen lock's question makes, so a takeover under way keeps its row.
            val standbys = PhoneStandby.of(mac)
            if (lost && standbys.isNotEmpty()) {
                Spacer(Modifier.height(PhoneTheme.space3))
                TakeOverSection(home, mac.name, standbys)
            }
    }
    if (asking) {
        AlertDialog(
            modifier = Modifier.semantics { testTagsAsResourceId = true },
            onDismissRequest = { asking = false },
            containerColor = palette.panel,
            title = {
                Text(
                    if (inReach) PhoneMessages.`phoneComputerLeaveAsk`(`computer` = mac.name) else PhoneMessages.`phoneComputerForgetAsk`(),
                    style = PhoneFonts.headline, color = palette.text,
                )
            },
            text = {
                Text(
                    if (inReach) PhoneMessages.`phoneComputerLeaveWarning`() else PhoneMessages.`phoneComputerForgetWarning`(),
                    style = PhoneFonts.callout, color = palette.secondary,
                )
            },
            dismissButton = { PhoneButton(PhoneMessages.`phoneComputerKeep`()) { asking = false } },
            confirmButton = {
                PhoneButton(
                    if (inReach) PhoneMessages.`phoneComputerLeaveConfirm`() else PhoneMessages.`phoneComputerForgetConfirm`(),
                    danger = true, tag = "computer-leave-confirm",
                ) {
                    asking = false
                    // The panel belongs to one computer's workspace, kept by its pin, so a switch closes this question.
                    if (inReach) home.leave(session) { refused = it } else home.forget(mac.pin)
                }
            },
        )
    }
}

/**
 * A row of Your computer's list under the computer shown: another kept computer, with a dot while it answers, or Add
 * another computer. Enter or Space presses it, and the arrows move among the rows.
 */
@Composable
private fun KeptRow(
    icon: ImageVector, title: String, line: String, tag: String, answers: Boolean = false, hint: String? = null,
    modifier: Modifier = Modifier, onPress: () -> Unit,
) {
    val palette = LocalPalette.current
    Row(
        modifier.fillMaxWidth().heightIn(min = 56.dp).clip(RoundedCornerShape(PhoneTheme.cardRadius))
            .background(palette.raised).border(1.dp, palette.line, RoundedCornerShape(PhoneTheme.cardRadius))
            .clickable(role = Role.Button, onClickLabel = hint, onClick = onPress)
            .padding(PhoneTheme.space3).testTag(tag),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(22.dp), contentAlignment = Alignment.Center) {
            Icon(icon, contentDescription = null, tint = palette.accent, modifier = Modifier.size(22.dp))
        }
        Spacer(Modifier.size(PhoneTheme.space3))
        Column(Modifier.weight(1f)) {
            Text(title, style = PhoneFonts.body, color = palette.text, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically) {
                if (answers) {
                    Box(Modifier.size(7.dp).background(palette.ok, CircleShape))
                    Spacer(Modifier.size(6.dp))
                }
                Text(line, style = PhoneFonts.caption, color = palette.secondary)
            }
        }
        Icon(PhoneIcons.chevronRight, contentDescription = null, tint = palette.muted, modifier = Modifier.size(20.dp))
    }
}

@Composable
private fun CoordinatorSettings(session: PhoneSession) {
    val scope = rememberCoroutineScope()
    var rules by remember(session) { mutableStateOf<JsonElement?>(null) }
    var integrations by remember(session) { mutableStateOf<JsonElement?>(null) }
    var failed by remember(session) { mutableStateOf(false) }
    LaunchedEffect(session) {
        rules = runCatching { session.ask(PhoneRequest.automations) }.getOrNull()
        integrations = runCatching { session.ask(PhoneRequest.integrations) }.getOrNull()
    }
    Text("Automation", style = PhoneFonts.headline)
    if (rules == null) Text("Unavailable on this computer. Check access or update Orbist.")
    if (rules != null && rules["rules"].list.isEmpty()) Text("No rules", modifier = Modifier.testTag("automation-empty"))
    rules["rules"].list.forEach { rule -> Text("${rule["name"].text} · ${rule["state"].text}") }
    if (rules["rules"].list.any { it["state"].text == "enabled" }) {
        androidx.compose.material3.TextButton(onClick = {
            scope.launch {
                failed = runCatching {
                    val key = PhoneJson.obj("key" to JsonPrimitive(java.util.UUID.randomUUID().toString()))
                    session.ask(PhoneRequest.automationPauseAll, listOf(key))
                    rules = session.ask(PhoneRequest.automations)
                }.isFailure
            }
        }) { Text("Pause all") }
    }
    Text("Integrations", style = PhoneFonts.headline)
    if (integrations == null) Text("Unavailable on this computer. Check access or update Orbist.")
    if (integrations != null && integrations["integrations"].list.isEmpty()) Text("No integrations", modifier = Modifier.testTag("integrations-empty"))
    integrations["integrations"].list.forEach { row ->
        val id = row["id"].text ?: return@forEach
        androidx.compose.material3.TextButton(onClick = {
            scope.launch {
                failed = runCatching {
                    integrations = session.ask(PhoneRequest.integrationCheck, listOf(JsonPrimitive(id)))
                }.isFailure
            }
        }) { Text("Check $id · ${row["health"].text}") }
    }
    if (failed) Text("Request unavailable. Check access and try again.")
}
