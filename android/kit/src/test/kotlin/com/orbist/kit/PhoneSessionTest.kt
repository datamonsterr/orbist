package com.orbist.kit

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.async
import kotlinx.coroutines.launch
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.advanceTimeBy
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test
import java.io.File

/**
 * The session's rules, ported from the iPhone's `ReadOnlySession` (`docs/ios.md`, "Reaching the computer"), against a
 * stand-in computer on virtual time: the hello and its first reads, the silence watch and Out of reach after the
 * patience, the replay of what was missed, a removed phone, and a change shown at the tap that the computer refuses.
 */
@OptIn(ExperimentalCoroutinesApi::class)
private typealias Computer = StandInComputer

class PhoneSessionTest {
    private val home = StandInComputer.home
    /** A card that arrives after the first read: the fixture's buoy card about its next step. */
    private val lights = JsonObject(home.list.single { it["id"].text == "c-buoys" } as JsonObject + mapOf(
        "id" to JsonPrimitive("c-lights"), "title" to JsonPrimitive("Three buoys need new lights"),
        "lifecycleId" to JsonPrimitive("life-lights-1"), "offerId" to JsonPrimitive("offer-lights-1"), "currentUpdateId" to JsonPrimitive("update-lights-1"),
    ))
    private val mac = JoinedMac(listOf("192.168.1.20:47623"), "a".repeat(43), "phone-1", "Studio")

    @Before fun words() = EnglishWords.use()

    private inner class Harness(val test: TestScope, val dials: MutableList<() -> PhoneSocket>) {
        val computers = mutableListOf<Computer>()
        val session = PhoneSession(
            mac = mac,
            dialer = { dials.removeFirstOrNull()?.invoke() ?: throw PhoneSocketEnded(null) },
            scope = test.backgroundScope,
            appVersion = "1.0.0",
            now = { test.testScheduler.currentTime },
            wall = { test.testScheduler.currentTime },
            random = { 1.0 },
            decoding = StandardTestDispatcher(test.testScheduler),
        )

        fun computer(): Computer = Computer().also { computers += it; dials += { it } }

        /** A computer whose Settings has its Notifications switch `on` or off. */
        fun switched(on: Boolean): Computer =
            Computer(mapOf(PhoneRequest.`notifications`.raw to JsonPrimitive(on))).also { computers += it; dials += { it } }

        fun answer(computer: Computer, cards: JsonElement = home) { computer.answer(cards); test.runCurrent() }

        fun welcome(computer: Computer, seq: Int, catchUp: String, access: String = "full") { computer.welcome(seq, catchUp, access); test.runCurrent() }
    }

    private fun TestScope.harness() = Harness(this, mutableListOf())

    @Test fun theHelloNamesAndroidAndTheFirstReadsBringTheComputerInReach() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        val hello = computer.sent.first()
        assertEquals("hello", hello["t"].text)
        assertEquals("view", hello["as"].text)
        assertEquals("android", hello["system"].text)
        assertNull("A first hello has nothing to replay from", hello["cursor"])
        assertEquals(PhoneReach.Reaching, h.session.reach.value)

        h.welcome(computer, seq = 0, catchUp = "reload")
        val reads = computer.invokes.map { it["channel"].text }.toSet()
        // A computer at contract 12 or later also answers the scene's observations, which the reach waits on as on the iPhone.
        assertEquals(setOf(PhoneContract.cards, PhoneContract.feed, PhoneRequest.`lastTurn`.raw, PhoneRequest.`firstRun`.raw,
            PhoneRequest.`conversationState`.raw, PhoneRequest.`computers`.raw, PhoneRequest.`board`.raw), reads)
        assertEquals("No words before every first read answers", PhoneReach.Reaching, h.session.reach.value)
        h.answer(computer)
        assertEquals(PhoneReach.InReach, h.session.reach.value)
        assertEquals(listOf("c-chart", "c-buoys", "c-tide"), h.session.cards.value.map { it.id })
        assertTrue(h.session.canChange)
        // The computer hears how long this catch-up took, by the phone's clock.
        assertEquals("shown", computer.sent.last()["t"].text)
    }

    @Test fun silencePastThePatienceCutsTheConnectionAndTheWordsSayOutOfReach() = runTest {
        val h = harness()
        val first = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(first, 0, "reload")
        h.answer(first)
        assertEquals(PhoneReach.InReach, h.session.reach.value)

        // Pongs are the computer heard: they keep In reach on a quiet connection.
        repeat(3) { advanceTimeBy(PinnedTransport.PING_EVERY_MS); first.pongs += 1 }
        advanceTimeBy(2_000)
        assertNull(first.cancelled)
        assertEquals(PhoneReach.InReach, h.session.reach.value)

        // Nothing at all for the patience: the watch cuts the socket.
        advanceTimeBy(PhoneSession.PATIENCE_MS + 1_500)
        assertEquals(1001, first.cancelled)
        assertEquals(PhoneSession.Cut.Quiet, h.session.lastCut)
        // In reach stays until the computer was last heard the patience ago, then the words follow the lost contact.
        advanceTimeBy(PhoneSession.PATIENCE_MS)
        assertEquals(PhoneReach.Lost, h.session.reach.value)
        assertFalse(h.session.canChange)
    }

    @Test fun aReplayReadsOnlyWhatWasMissedAndNamesTheCatchUp() = runTest {
        val h = harness()
        val first = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(first, 0, "reload")
        h.answer(first)
        // The computer goes away; after the patience the words say Out of reach, and the next round dials again.
        val second = h.computer()
        first.cancel(1001)
        advanceTimeBy(PhoneSession.PATIENCE_MS + 1)
        runCurrent()
        val hello = second.sent.first()
        assertEquals("e1", hello["cursor"]["epoch"].text)
        assertEquals(0, hello["cursor"]["seq"].whole)

        h.welcome(second, seq = 1, catchUp = "replay")
        assertEquals(PhoneReach.CatchingUp, h.session.reach.value)
        assertEquals(PhoneCatchUp.Replay, h.session.catchingUp.value)
        assertTrue("A replay sends no first reads again", second.invokes.isEmpty())
        val withoutChart = JsonArray(home.list.filter { it["id"].text != "c-chart" })
        second.frame("t" to "push", "seq" to 1, "channel" to "inf:cards", "payload" to withoutChart)
        runCurrent()
        assertEquals(PhoneReach.InReach, h.session.reach.value)
        assertNull(h.session.catchingUp.value)
        assertEquals(listOf("c-buoys", "c-tide"), h.session.cards.value.map { it.id })
    }

    @Test fun twoRefusalsAsAPhoneTheComputerNoLongerListsMeanRemoved() = runTest {
        val h = harness()
        var removed = false
        h.session.onRemoved = { removed = true }
        h.dials += { throw PhoneDialStatus(401) }
        h.dials += { throw PhoneDialStatus(401) }
        h.session.start()
        runCurrent()
        assertEquals(PhoneReach.Lost, h.session.reach.value)
        advanceTimeBy(PhoneSession.wait(1, 1.0) + 1)
        runCurrent()
        assertEquals(PhoneReach.Removed, h.session.reach.value)
        assertTrue(removed)
    }

    @Test fun theUnpairedFrameRemovesThePhone() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(computer, 0, "reload")
        h.answer(computer)
        computer.frame("t" to "unpaired")
        runCurrent()
        assertEquals(PhoneReach.Removed, h.session.reach.value)
        assertTrue(h.session.cards.value.isEmpty())
        assertEquals(1000, computer.cancelled)
    }

    @Test fun aRefusedCloseReturnsTheCardWithTheComputersWords() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(computer, 0, "reload")
        h.answer(computer)
        val tap = backgroundScope.async {
            runCatching {
                h.session.change(
                    PhoneIntent.Kind.Close("c-chart", "life-chart-1", "offer-chart-1"),
                    PhoneCardRequest.`close`, listOf(JsonPrimitive("c-chart")),
                )
            }
        }
        runCurrent()
        assertEquals("The card leaves at the tap", listOf("c-buoys", "c-tide"), h.session.cards.value.map { it.id })
        val sent = computer.invokes.last()
        assertEquals(PhoneCardRequest.`close`.raw, sent["channel"].text)
        computer.frame("t" to "result", "id" to sent["id"].whole, "ok" to false, "error" to mapOf("message" to "The card changed."))
        runCurrent()
        assertTrue(tap.await().isFailure)
        assertEquals(listOf("c-chart", "c-buoys", "c-tide"), h.session.cards.value.map { it.id })
        assertEquals("The card changed.", h.session.changeNotice.value?.words)
        assertEquals("c-chart", h.session.changeNotice.value?.place)
    }

    /**
     * #426, "Critique on plan cards": Critique answers nothing, so its press goes as the card's `act` and the card stays on
     * the stage before and after the computer accepts it; a refusal says why at the card, which never left.
     */
    @Test fun aCritiquePressSendsItsActionAndLeavesTheCardOnTheStage() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(computer, 0, "reload")
        h.answer(computer)
        val critique = PhoneJson.obj("id" to JsonPrimitive("critique"), "label" to JsonPrimitive("Critique"), "critique" to JsonPrimitive(true))
        assertTrue(PhoneCard.isCritique(critique))
        assertFalse(PhoneCard.isCritique(PhoneJson.obj("id" to JsonPrimitive("approve"), "default" to JsonPrimitive(true))))

        fun press() = backgroundScope.async {
            runCatching { h.session.pressInPlace(PhoneCardRequest.`act`, listOf(JsonPrimitive("c-chart"), JsonPrimitive("critique")), "c-chart") }
        }
        val accepted = press()
        runCurrent()
        assertEquals("The card stays at the tap", listOf("c-chart", "c-buoys", "c-tide"), h.session.cards.value.map { it.id })
        val sent = computer.invokes.last()
        assertEquals(PhoneCardRequest.`act`.raw, sent["channel"].text)
        assertEquals(JsonArray(listOf(JsonPrimitive("c-chart"), JsonPrimitive("critique"))), sent["args"])
        computer.frame("t" to "result", "id" to sent["id"].whole, "ok" to true, "value" to null)
        runCurrent()
        assertTrue(accepted.await().isSuccess)
        assertEquals("The card stays once accepted", listOf("c-chart", "c-buoys", "c-tide"), h.session.cards.value.map { it.id })

        val refused = press()
        runCurrent()
        computer.frame("t" to "result", "id" to computer.invokes.last()["id"].whole, "ok" to false, "error" to mapOf("message" to "The card changed."))
        runCurrent()
        assertTrue(refused.await().isFailure)
        assertEquals(listOf("c-chart", "c-buoys", "c-tide"), h.session.cards.value.map { it.id })
        assertEquals("The card changed.", h.session.changeNotice.value?.words)
        assertEquals("c-chart", h.session.changeNotice.value?.place)
    }

    /**
     * The design skill's Android section: the soft tap plays on the iPhone's moments only, a footer choice or reply the
     * computer accepted; a refused choice and a seen update play none.
     */
    @Test fun anAcceptedChoiceTapsOnceAndARefusedChoiceOrSeenChangeTapsNone() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(computer, 0, "reload")
        h.answer(computer)
        var taps = 0
        backgroundScope.launch { h.session.taps.collect { taps += 1 } }
        runCurrent()

        fun answerLast(ok: Boolean = true) {
            val id = computer.invokes.last()["id"].whole
            if (ok) computer.frame("t" to "result", "id" to id, "ok" to true, "value" to null)
            else computer.frame("t" to "result", "id" to id, "ok" to false, "error" to mapOf("message" to "The card changed."))
            runCurrent()
        }
        fun choose(taps: Boolean) {
            backgroundScope.launch {
                runCatching {
                    h.session.change(PhoneIntent.Kind.Choose("c-chart", "life-chart-1", "offer-chart-1"), PhoneCardRequest.`act`,
                        listOf(JsonPrimitive("c-chart"), JsonPrimitive("publish")), taps = taps)
                }
            }
            runCurrent()
        }
        backgroundScope.launch {
            runCatching {
                h.session.change(PhoneIntent.Kind.Seen("c-chart", "life-chart-1", "u-1"), PhoneCardRequest.`seenUpdate`,
                    listOf(JsonPrimitive("c-chart"), JsonPrimitive("life-chart-1"), JsonPrimitive("u-1")))
            }
        }
        runCurrent()
        answerLast()
        assertEquals("Showing an updated card plays no tap", 0, taps)

        choose(taps = true)
        assertEquals("No tap before the computer answers", 0, taps)
        answerLast(ok = false)
        assertEquals("A refused choice plays no tap", 0, taps)

        choose(taps = true)
        answerLast()
        assertEquals("An accepted choice plays one tap", 1, taps)
    }

    /**
     * The desktop takes `inf:cards:seen-update` as card, lifecycle and update (src/shared/channels/cards.ts); the live
     * proof showed it refusing any other shape. A sighting it refuses leaves the card new and says nothing, as on the
     * iPhone.
     */
    @Test fun readingACardSendsItsSightingInTheDesktopsShapeAndARefusalSaysNothing() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(computer, 0, "reload")
        h.answer(computer)

        h.session.markSeen(h.session.cards.value.first { it.id == "c-chart" })
        runCurrent()
        val sighting = computer.invokes.last()
        assertEquals(PhoneCardRequest.`seenUpdate`.raw, sighting["channel"].text)
        assertEquals("The sighting names card, lifecycle and update",
            JsonArray(listOf(JsonPrimitive("c-chart"), JsonPrimitive("life-chart-1"), JsonPrimitive("update-chart-1"))), sighting["args"])

        computer.frame("t" to "result", "id" to sighting["id"].whole, "ok" to false, "error" to mapOf("message" to "Rejected inf:cards:seen-update: malformed request"))
        runCurrent()
        assertNull("A refused sighting says nothing", h.session.changeNotice.value)
    }

    /**
     * INF-11813, as the iPhone's `owedSightings`: a sighting the computer refused is sent again once a reconnect brings it
     * back in reach, so a card the person read does not stay new; one for a card the computer has marked since is let go.
     */
    @Test fun aRefusedSightingIsSentAgainOnceTheComputerIsBackInReach() = runTest {
        val h = harness()
        val first = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(first, 0, "reload")
        h.answer(first)
        fun sightings(computer: Computer) = computer.invokes.filter { it["channel"].text == PhoneCardRequest.`seenUpdate`.raw }
        fun refuse(computer: Computer) {
            computer.frame("t" to "result", "id" to sightings(computer).last()["id"].whole, "ok" to false, "error" to mapOf("message" to "This home does not take the sighting"))
            runCurrent()
        }
        h.session.markSeen(h.session.cards.value.first { it.id == "c-chart" })
        runCurrent()
        refuse(first)
        h.session.markSeen(h.session.cards.value.first { it.id == "c-buoys" })
        runCurrent()
        refuse(first)
        assertFalse("A refused card stays new", h.session.cards.value.first { it.id == "c-chart" }.currentUpdateSeen)
        assertEquals(2, sightings(first).size)

        // The computer marked the buoys card seen while the phone was away, as when the person read it there.
        val buoysMarked = JsonArray(home.list.map { card ->
            if (card["id"].text == "c-buoys") JsonObject(card as JsonObject + ("currentUpdateSeen" to JsonPrimitive(true))) else card
        })
        val second = h.computer()
        first.cancel(1001)
        advanceTimeBy(PhoneSession.PATIENCE_MS + 1)
        runCurrent()
        h.welcome(second, 0, "reload")
        assertTrue("Nothing goes before the computer is back in reach", sightings(second).isEmpty())
        h.answer(second, buoysMarked)
        assertEquals(PhoneReach.InReach, h.session.reach.value)
        assertEquals("Only the chart's sighting is owed",
            listOf(JsonArray(listOf(JsonPrimitive("c-chart"), JsonPrimitive("life-chart-1"), JsonPrimitive("update-chart-1")))),
            sightings(second).map { it["args"] })
    }

    /**
     * INF-11856, the iPhone's new-card notice (`docs/ios.md`, "Notifications"): the cards of the first read are learned,
     * not announced; a card that arrives later is named by the notice once the computer's Notifications switch reads on,
     * and reading that card takes the notice down.
     */
    @Test fun aCardThatArrivesAfterTheFirstReadRaisesTheNoticeUntilItIsRead() = runTest {
        val h = harness()
        val computer = h.switched(on = true)
        h.session.start()
        runCurrent()
        h.welcome(computer, 0, "reload")
        h.answer(computer)
        assertNull("The first read's cards are learned, not announced", h.session.notice.value)

        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:cards", "payload" to JsonArray(home.list + lights))
        runCurrent()
        assertTrue("The arrival reads the Notifications switch", computer.invokes.any { it["channel"].text == PhoneRequest.`notifications`.raw })
        h.answer(computer)
        assertEquals(PhoneNotice("c-lights", "Three buoys need new lights"), h.session.notice.value)

        h.session.markSeen(h.session.cards.value.first { it.id == "c-lights" })
        assertNull("Reading the card takes its notice down", h.session.notice.value)
    }

    @Test fun connectedAlertsLearnReadsAndReplayAndOnlyAnnounceFreshActionableCardsOnce() = runTest {
        val h = harness()
        val first = h.computer()
        val sent = mutableListOf<String>()
        h.session.onLiveCard = { sent.add(it) }
        h.session.start()
        runCurrent()
        h.welcome(first, 0, "reload")
        h.answer(first)
        val second = h.computer()
        first.cancel(1001)
        advanceTimeBy(PhoneSession.PATIENCE_MS + 1)
        runCurrent()
        h.welcome(second, 1, "replay")
        fun push(seq: Int, vararg cards: JsonObject) {
            second.frame("t" to "push", "seq" to seq, "channel" to "inf:cards", "payload" to JsonArray(home.list + cards))
            runCurrent()
        }
        fun card(id: String, key: String, value: JsonElement) =
            JsonObject(lights + mapOf("id" to JsonPrimitive(id), key to value))
        push(1, lights)
        push(2)
        push(3, lights, card("seen", "currentUpdateSeen", JsonPrimitive(true)), card("past", "ending", JsonObject(emptyMap())),
            card("waiting", "awaiting", JsonPrimitive("answer")), card("aside", "minimized", JsonPrimitive(true)))
        assertTrue(sent.isEmpty())
        val fresh = card("fresh", "currentUpdateSeen", JsonPrimitive(false))
        push(4, fresh)
        push(5, fresh)
        assertEquals(listOf("fresh"), sent)
        assertEquals(PhoneNotice("fresh", PhoneMessages.`phonePushCardReady`()), h.session.notice.value)
        push(6)
        assertNull(h.session.notice.value)
        h.session.onLiveCard = { false }
        push(7, card("off", "currentUpdateSeen", JsonPrimitive(false)))
        assertNull(h.session.notice.value)
    }

    /** The iPhone's rule: with the computer's Notifications switch off, a card that arrives raises no notice. */
    @Test fun aCardThatArrivesWhileNotificationsAreOffRaisesNoNotice() = runTest {
        val h = harness()
        val computer = h.switched(on = false)
        h.session.start()
        runCurrent()
        h.welcome(computer, 0, "reload")
        h.answer(computer)

        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:cards", "payload" to JsonArray(home.list + lights))
        runCurrent()
        h.answer(computer)
        assertTrue("The arrival reads the Notifications switch", computer.invokes.any { it["channel"].text == PhoneRequest.`notifications`.raw })
        assertNull(h.session.notice.value)
    }

    /**
     * A card's picture asked while the first reads are still out waits for In reach instead of failing for good, and
     * one a reconnect fails is asked again on the next reach, as the iPhone's card files are (`docs/ios.md`, "Cards").
     */
    @Test fun aCardFileWaitsForInReachAndIsAskedAgainAfterAReconnect() = runTest {
        val h = harness()
        val first = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(first, 0, "reload")
        val picture = backgroundScope.async { runCatching { h.session.readCardFile(PhoneCardRequest.`picture`, listOf(JsonPrimitive(PICTURE))) } }
        runCurrent()
        fun asked(computer: Computer) = computer.invokes.filter { it["channel"].text == PhoneCardRequest.`picture`.raw }
        assertTrue("Nothing is asked before In reach", asked(first).isEmpty())

        h.answer(first)
        assertEquals(PhoneReach.InReach, h.session.reach.value)
        assertEquals(JsonArray(listOf(JsonPrimitive(PICTURE))), asked(first).single()["args"])

        // The connection drops with the read out: it fails with the socket and waits for the next reach.
        val second = h.computer()
        first.cancel(1001)
        advanceTimeBy(PhoneSession.PATIENCE_MS + 1)
        runCurrent()
        h.welcome(second, 0, "reload")
        assertTrue("The read waits while the second connection catches up", asked(second).isEmpty())
        assertFalse(picture.isCompleted)
        h.answer(second)
        val again = asked(second).single()
        val file = PhoneJson.obj("data" to JsonPrimitive("iVBORw0KGgo="), "contentType" to JsonPrimitive("image/png"))
        second.frame("t" to "result", "id" to again["id"].whole, "ok" to true, "value" to file)
        runCurrent()
        assertEquals(file, picture.await().getOrThrow())
    }

    /**
     * A sent picture's read cut by a quick reconnect is asked again on the next reach, though the words never left In
     * reach: the iPhone's rows read again on its contact, not its words (`PhoneSentRows.swift`).
     */
    @Test fun aSentPictureCutByAQuickReconnectIsAskedAgain() = runTest {
        val h = harness()
        val first = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(first, 0, "reload")
        h.answer(first)
        val sent = PhoneSentPictures(JsonPrimitive("ask-1"), listOf(PhoneSentPictures.Picture("p1", "buoy-survey.png", "image/png", 8)))
        val picture = backgroundScope.async { h.session.sentPicture(sent, 1) }
        runCurrent()
        fun asked(computer: Computer) = computer.invokes.filter { it["channel"].text == PhoneRequest.`sentPicture`.raw }
        assertEquals(JsonArray(listOf(JsonPrimitive("ask-1"), JsonPrimitive(1))), asked(first).single()["args"])
        val reachedBefore = h.session.reachCount.value

        val second = h.computer()
        first.cancel(1001)
        runCurrent()
        h.welcome(second, 0, "reload")
        h.answer(second)
        assertEquals(PhoneReach.InReach, h.session.reach.value)
        // The count a row keys its reads again on rises though the words never left In reach.
        assertEquals(reachedBefore + 1, h.session.reachCount.value)
        assertFalse(picture.isCompleted)
        val again = asked(second).single()
        val ready = PhoneJson.obj("state" to JsonPrimitive("ready"), "mimeType" to JsonPrimitive("image/png"), "data" to JsonPrimitive("iVBORw0KGgo="))
        second.frame("t" to "result", "id" to again["id"].whole, "ok" to true, "value" to ready)
        runCurrent()
        assertEquals(PhoneSentPictureRead("ready", "image/png", "iVBORw0KGgo="), picture.await())
    }

    @Test fun aRemovedPhoneEndsACardFilesWait() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(computer, 0, "reload")
        val picture = backgroundScope.async { runCatching { h.session.readCardFile(PhoneCardRequest.`picture`, listOf(JsonPrimitive(PICTURE))) } }
        runCurrent()
        computer.frame("t" to "unpaired")
        runCurrent()
        assertEquals(PhoneReach.Removed, h.session.reach.value)
        assertEquals(PhoneError.Unavailable, picture.await().exceptionOrNull())
    }

    /**
     * The captain's cap on Android's photo set: a message longer than OkHttp sends would close the connection and be
     * lost, so it is refused before anything is sent, the box gets its message back and the connection stays up.
     */
    @Test fun aMessageTooLongToSendIsRefusedBeforeSendingAndPutBack() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(computer, 0, "reload")
        h.answer(computer)
        val sentBefore = computer.invokes.size
        var restored = false
        val words = "a".repeat(16 * 1024 * 1024)
        val refused = runCatching {
            h.session.change(PhoneIntent.Kind.Send(words, null), PhoneRequest.`converse`, listOf(JsonPrimitive(words)), restore = { restored = true })
        }.exceptionOrNull()
        assertTrue(refused is PhoneError.Refused)
        assertEquals(sentBefore, computer.invokes.size)
        assertTrue("The box gets its message back", restored)
        assertEquals(PhoneMessages.`phoneComposerTooLong`(), h.session.changeNotice.value?.words)
        assertEquals(PhoneReach.InReach, h.session.reach.value)
    }

    @Test fun aChangeWhileOutOfReachIsRefusedWithTheReachWords() = runTest {
        val h = harness()
        h.session.start()
        runCurrent()
        val refused = runCatching { h.session.change(PhoneCardRequest.`close`, listOf(JsonPrimitive("c-chart"))) }.exceptionOrNull()
        assertEquals(PhoneError.Unavailable, refused)
        assertEquals(PhoneMessages.`phoneSessionOutOfReach`(), h.session.changeRefusal)
    }

    /**
     * INF-11839: a card's choice tapped once the computer is out of reach comes back with the words that say changes
     * are off, as the iPhone's `settle` takes an unavailable change back, and never the join screen's words.
     */
    @Test fun aChoiceTappedOutOfReachComesBackWithTheChangesOffWords() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(computer, 0, "reload")
        h.answer(computer)
        computer.cancel(1001)
        advanceTimeBy(PhoneSession.PATIENCE_MS + 1)
        runCurrent()
        assertEquals(PhoneReach.Lost, h.session.reach.value)
        var restored = false
        val refused = runCatching {
            h.session.change(
                PhoneIntent.Kind.Choose("c-chart", "life-chart-1", "offer-chart-1"), PhoneCardRequest.`act`,
                listOf(JsonPrimitive("c-chart"), JsonPrimitive("approve")), restore = { restored = true },
            )
        }.exceptionOrNull()
        assertEquals(PhoneError.Unavailable, refused)
        assertEquals(PhoneMessages.`phoneSessionOutOfReach`(), h.session.changeNotice.value?.words)
        assertEquals("c-chart", h.session.changeNotice.value?.place)
        assertEquals("The card comes back to the stage", listOf("c-chart", "c-buoys", "c-tide"), h.session.cards.value.map { it.id })
        assertTrue("The reply's words come back", restored)
    }

    /** Review finding: a dial that opened just after the round's limit closed its channel crashed the app. */
    @Test fun aDialThatOpensAfterTheRoundsLimitIsClosedAndNothingCrashes() = runTest {
        val late = Computer()
        val session = PhoneSession(
            mac = mac.copy(addresses = listOf("192.168.1.20:47623", "192.168.1.21:47623")),
            dialer = { address ->
                if (address.startsWith("192.168.1.20")) throw PhoneSocketEnded(null)
                // Opens at the limit's own moment, but after the limit's turn: the channel is closed by then.
                kotlinx.coroutines.delay(PhoneSession.DIAL_LIMIT_MS)
                kotlinx.coroutines.yield()
                late
            },
            scope = backgroundScope,
            appVersion = "1.0.0",
            now = { testScheduler.currentTime },
            wall = { testScheduler.currentTime },
            random = { 1.0 },
            decoding = StandardTestDispatcher(testScheduler),
        )
        session.start()
        advanceTimeBy(PhoneSession.DIAL_LIMIT_MS + 1)
        runCurrent()
        assertEquals("The late socket is closed, never kept", 1001, late.cancelled)
        assertTrue(late.sent.isEmpty())
        assertEquals(PhoneReach.Lost, session.reach.value)
    }

    @Test fun roundsWaitLongerEachTimeUpToFourteenSeconds() {
        assertEquals(2_000, PhoneSession.wait(1, 1.0))
        assertEquals(8_000, PhoneSession.wait(3, 1.0))
        assertEquals(10_000, PhoneSession.wait(3, 1.25))
        assertEquals(14_000, PhoneSession.wait(5, 1.0))
        assertEquals(14_000, PhoneSession.wait(40, 1.25))
    }

    @Test fun welcomeReadsWorkspaceCapabilitiesAndPairingIdWithoutInferringFromMajor() = runTest {
        val h = harness()
        val legacy = h.computer()
        h.session.start()
        runCurrent()
        legacy.welcome(seq = 0, catchUp = "reload")
        runCurrent()
        h.answer(legacy)
        assertFalse(h.session.homeHasWorkspaceV1.value)
        assertFalse(h.session.homeHasKeyedAsksV1.value)
        assertNull(h.session.orbistPairingId.value)

        // New grant / reconnect with workspace capabilities and opaque orbistPairingId.
        val scoped = h.computer()
        legacy.cancel(1001)
        advanceTimeBy(PhoneSession.wait(1, 1.0) + 1)
        runCurrent()
        scoped.welcome(
            seq = 0,
            catchUp = "reload",
            changes = listOf("orbist-workspace-v1", "orbist-keyed-asks-v1"),
            orbistPairingId = "pair-grant-1",
        )
        runCurrent()
        h.answer(scoped)
        assertTrue(h.session.homeHasWorkspaceV1.value)
        assertTrue(h.session.homeHasKeyedAsksV1.value)
        assertEquals("pair-grant-1", h.session.orbistPairingId.value)
    }

    @Test fun scopedCoordinatorPassesProjectIdToLastTurnAndStateAndIsolatesFocusSwitches() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        computer.welcome(
            seq = 0,
            catchUp = "reload",
            changes = listOf("orbist-workspace-v1", "orbist-keyed-asks-v1"),
            orbistPairingId = "pair-1",
        )
        runCurrent()
        h.answer(computer)

        // All projects: projectId is omitted.
        val initialLastTurn = computer.invokes.last { it["channel"].text == PhoneRequest.`lastTurn`.raw }
        assertTrue(initialLastTurn["args"].list.isEmpty())

        // Switch to project/1: immediately clears prior lastTurn & busy, requests scoped last-turn and state.
        h.session.setProjectFocus("project/1")
        runCurrent()
        assertNull(h.session.lastTurn.value)
        assertFalse(h.session.firstmateBusy.value)
        val p1TurnInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`lastTurn`.raw }
        val p1StateInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`conversationState`.raw }
        assertEquals("project/1", p1TurnInvoke["args"].list.firstOrNull()?.get("projectId").text)
        assertEquals("project/1", p1StateInvoke["args"].list.firstOrNull()?.get("projectId").text)

        // Switch to project/2 BEFORE project/1 answers: project/1's late response must be ignored!
        h.session.setProjectFocus("project/2")
        runCurrent()
        computer.frame("t" to "result", "id" to p1TurnInvoke["id"].whole, "ok" to true, "value" to PhoneJson.obj("you" to JsonPrimitive("stale p1")))
        computer.frame("t" to "result", "id" to p1StateInvoke["id"].whole, "ok" to true, "value" to PhoneJson.obj("busy" to JsonPrimitive(true)))
        runCurrent()
        assertNull("Stale p1 lastTurn must not leak into p2", h.session.lastTurn.value)
        assertFalse("Stale p1 busy must not leak into p2", h.session.firstmateBusy.value)

        // Answer project/2's reads.
        val p2TurnInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`lastTurn`.raw }
        val p2StateInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`conversationState`.raw }
        computer.frame("t" to "result", "id" to p2TurnInvoke["id"].whole, "ok" to true, "value" to PhoneJson.obj("you" to JsonPrimitive("hello p2")))
        computer.frame("t" to "result", "id" to p2StateInvoke["id"].whole, "ok" to true, "value" to PhoneJson.obj("busy" to JsonPrimitive(true)))
        runCurrent()
        assertEquals("hello p2", h.session.lastTurn.value["you"].text)
        assertTrue(h.session.firstmateBusy.value)
    }

    @Test fun refusedScopedLastTurnAndStateDoNotDropSocketAndRecoverWithFreshBoard() = runTest {
        val h = harness()
        val boardWithoutRemoved = PhoneJson.obj(
            "seq" to JsonPrimitive(2),
            "tasks" to JsonArray(emptyList()),
            "projects" to JsonArray(listOf(
                PhoneJson.obj("id" to JsonPrimitive("project/1"), "name" to JsonPrimitive("Observatory")),
                PhoneJson.obj("id" to JsonPrimitive("project/2"), "name" to JsonPrimitive("Beacon")),
            )),
        )
        val computer = Computer(mapOf(PhoneRequest.`board`.raw to boardWithoutRemoved))
        h.dials += { computer }
        // Simulate saved stale focus before welcome/board arrives.
        h.session.setProjectFocus("project/removed")
        h.session.start()
        runCurrent()
        computer.welcome(
            seq = 0,
            catchUp = "reload",
            changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneSession.KEYED_ASKS_V1_CHANGE),
            orbistPairingId = "pair-1",
        )
        runCurrent()

        // Even if a scoped lastTurn/state was sent and refused with ok:false, socket must NOT drop.
        computer.invokes.filter {
            it["channel"].text == PhoneRequest.`lastTurn`.raw || it["channel"].text == PhoneRequest.`conversationState`.raw
        }.forEach { invoke ->
            if (invoke["args"].list.firstOrNull()?.get("projectId").text == "project/removed") {
                computer.frame(
                    "t" to "result",
                    "id" to invoke["id"].whole,
                    "ok" to false,
                    "error" to mapOf("message" to "unknown project"),
                )
            }
        }
        runCurrent()
        assertNull("Refused scoped read must not cancel socket", computer.cancelled)

        // Answer remaining initial reads (cards, feed, board, etc.), then answer the reconciled aggregate lastTurn/state.
        h.answer(computer)
        runCurrent()
        h.answer(computer)
        assertEquals(PhoneReach.InReach, h.session.reach.value)
        assertNull("Stale focus must reconcile to All projects once fresh board arrives", h.session.projectFocus.value)

        // Aggregate lastTurn/state should be requested after stale focus clears, and a mid-session refused scoped read must not drop socket either.
        h.session.setProjectFocus("project/1")
        runCurrent()
        val p1Turn = computer.invokes.last { it["channel"].text == PhoneRequest.`lastTurn`.raw }
        val p1State = computer.invokes.last { it["channel"].text == PhoneRequest.`conversationState`.raw }
        computer.frame("t" to "result", "id" to p1Turn["id"].whole, "ok" to false, "error" to mapOf("message" to "unknown project"))
        computer.frame("t" to "result", "id" to p1State["id"].whole, "ok" to false, "error" to mapOf("message" to "unknown project"))
        runCurrent()
        assertEquals(PhoneReach.InReach, h.session.reach.value)
        assertNull(computer.cancelled)
        assertNull(h.session.lastTurn.value)
        assertFalse(h.session.firstmateBusy.value)
    }

    @Test fun staleAggregateReplyDroppedAfterSwitchingToFocusedProject() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        computer.welcome(
            seq = 0,
            catchUp = "reload",
            changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneSession.KEYED_ASKS_V1_CHANGE),
            orbistPairingId = "pair-1",
        )
        runCurrent()

        // Answer everything except lastTurn & conversationState while in aggregate (null) focus.
        val aggTurnInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`lastTurn`.raw }
        val aggStateInvoke = computer.invokes.last { it["channel"].text == PhoneRequest.`conversationState`.raw }
        for (invoke in computer.invokes) {
            val ch = invoke["channel"].text
            if (ch == PhoneRequest.`lastTurn`.raw || ch == PhoneRequest.`conversationState`.raw) continue
            val id = invoke["id"].whole ?: continue
            val value = when (ch) {
                PhoneContract.cards -> home
                PhoneContract.feed -> JsonArray(emptyList())
                PhoneRequest.`firstRun`.raw -> PhoneJson.obj("gateOpen" to JsonPrimitive(false))
                PhoneRequest.`computers`.raw -> JsonArray(emptyList())
                PhoneRequest.`board`.raw -> PhoneJson.obj("seq" to JsonPrimitive(1), "tasks" to JsonArray(emptyList()), "projects" to JsonArray(emptyList()))
                else -> JsonNull
            }
            computer.frame("t" to "result", "id" to id, "ok" to true, "value" to value)
        }
        runCurrent()

        // Switch to project/1 BEFORE aggregate (null) lastTurn & conversationState answer.
        h.session.setProjectFocus("project/1")
        runCurrent()
        computer.frame("t" to "result", "id" to aggTurnInvoke["id"].whole, "ok" to true, "value" to PhoneJson.obj("you" to JsonPrimitive("aggregate turn")))
        computer.frame("t" to "result", "id" to aggStateInvoke["id"].whole, "ok" to true, "value" to PhoneJson.obj("busy" to JsonPrimitive(true)))
        runCurrent()

        assertNull("Stale aggregate (null) lastTurn must not leak into project/1", h.session.lastTurn.value)
        assertFalse("Stale aggregate (null) busy must not leak into project/1", h.session.firstmateBusy.value)
    }

    @Test fun aggregateBusyPushAndOtherProjectEventsDoNotBleedIntoFocusedSession() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        computer.welcome(
            seq = 0,
            catchUp = "reload",
            changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneSession.KEYED_ASKS_V1_CHANGE),
            orbistPairingId = "pair-1",
        )
        runCurrent()
        h.answer(computer)

        h.session.setProjectFocus("project/1")
        runCurrent()
        val p1Turn = computer.invokes.last { it["channel"].text == PhoneRequest.`lastTurn`.raw }
        val p1State = computer.invokes.last { it["channel"].text == PhoneRequest.`conversationState`.raw }
        computer.frame("t" to "result", "id" to p1Turn["id"].whole, "ok" to true, "value" to JsonNull)
        computer.frame("t" to "result", "id" to p1State["id"].whole, "ok" to true, "value" to PhoneJson.obj("busy" to JsonPrimitive(false)))
        runCurrent()
        assertFalse(h.session.firstmateBusy.value)

        // Aggregate busy push (no projectId) must NOT flip focused project/1 busy to true.
        computer.frame("t" to "push", "seq" to 1, "channel" to "inf:event", "payload" to PhoneJson.obj("type" to JsonPrimitive("firstmate_state"), "busy" to JsonPrimitive(true)))
        runCurrent()
        assertFalse("Aggregate busy push must not bleed into focused project", h.session.firstmateBusy.value)

        // Other project busy push must NOT flip focused project/1 busy to true.
        computer.frame("t" to "push", "seq" to 2, "channel" to "inf:event", "payload" to PhoneJson.obj("type" to JsonPrimitive("firstmate_state"), "projectId" to JsonPrimitive("project/2"), "busy" to JsonPrimitive(true)))
        runCurrent()
        assertFalse("Other project busy push must not bleed into focused project", h.session.firstmateBusy.value)

        // Matching project busy push DOES update focused project/1 busy.
        computer.frame("t" to "push", "seq" to 3, "channel" to "inf:event", "payload" to PhoneJson.obj("type" to JsonPrimitive("firstmate_state"), "projectId" to JsonPrimitive("project/1"), "busy" to JsonPrimitive(true)))
        runCurrent()
        assertTrue("Matching project busy push must update focused project", h.session.firstmateBusy.value)
    }

    @Test fun scopedTakeBackIntentDoesNotBleedIntoAnotherProjectLastTurn() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        computer.welcome(
            seq = 0,
            catchUp = "reload",
            changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneSession.KEYED_ASKS_V1_CHANGE, PhoneContract.takeBackMessage),
            orbistPairingId = "pair-1",
        )
        runCurrent()
        h.answer(computer)

        h.session.setProjectFocus("project/1")
        runCurrent()
        val p1Turn = computer.invokes.last { it["channel"].text == PhoneRequest.`lastTurn`.raw }
        val p1State = computer.invokes.last { it["channel"].text == PhoneRequest.`conversationState`.raw }
        computer.frame("t" to "result", "id" to p1Turn["id"].whole, "ok" to true, "value" to PhoneJson.obj("you" to JsonPrimitive("p1 msg"), "askId" to JsonPrimitive("ask-1")))
        computer.frame("t" to "result", "id" to p1State["id"].whole, "ok" to true, "value" to PhoneJson.obj("busy" to JsonPrimitive(false)))
        runCurrent()

        // Start takeBack on project/1 (in-flight).
        val job = launch { h.session.takeBack("ask-1") }
        runCurrent()
        assertEquals(true, h.session.lastTurn.value?.get("takenBack")?.toString()?.toBooleanStrictOrNull())

        // Switch to project/2: if project/2 happens to have same askId or any turn, project/1's TakeBack must not bleed!
        h.session.setProjectFocus("project/2")
        runCurrent()
        val p2Turn = computer.invokes.last { it["channel"].text == PhoneRequest.`lastTurn`.raw }
        val p2State = computer.invokes.last { it["channel"].text == PhoneRequest.`conversationState`.raw }
        computer.frame("t" to "result", "id" to p2Turn["id"].whole, "ok" to true, "value" to PhoneJson.obj("you" to JsonPrimitive("p2 msg"), "askId" to JsonPrimitive("ask-1")))
        computer.frame("t" to "result", "id" to p2State["id"].whole, "ok" to true, "value" to PhoneJson.obj("busy" to JsonPrimitive(false)))
        runCurrent()
        assertFalse("project/1 TakeBack must not mark project/2 lastTurn as takenBack", h.session.lastTurn.value?.get("takenBack")?.toString() == "true")
        job.cancel()
    }

    @Test fun boardFreshIsFalseUntilBothWelcomeAndFreshBoardCompleteAndResetsOnDisconnect() = runTest {
        val h = harness()
        val computer = h.computer()
        h.session.start()
        runCurrent()
        h.welcome(computer, seq = 0, catchUp = "reload")
        assertFalse(h.session.boardFresh.value)

        // Answer all initial reads EXCEPT board: reach becomes InReach, but boardFresh must stay false!
        val boardInvoke = computer.invokes.first { it["channel"].text == PhoneRequest.`board`.raw }
        for (inv in computer.invokes) {
            if (inv["id"].whole == boardInvoke["id"].whole) continue
            val value: JsonElement = when (inv["channel"].text) {
                PhoneContract.cards -> home
                PhoneContract.feed -> JsonArray(emptyList())
                PhoneRequest.`firstRun`.raw -> PhoneJson.obj("done" to JsonPrimitive(true))
                else -> JsonNull
            }
            computer.frame("t" to "result", "id" to inv["id"].whole, "ok" to true, "value" to value)
        }
        runCurrent()
        assertEquals(PhoneReach.InReach, h.session.reach.value)
        assertFalse("boardFresh must wait for fresh board", h.session.boardFresh.value)

        // Now board arrives -> boardFresh becomes true.
        computer.frame(
            "t" to "result",
            "id" to boardInvoke["id"].whole,
            "ok" to true,
            "value" to PhoneJson.obj("seq" to JsonPrimitive(1), "tasks" to JsonArray(emptyList()), "projects" to JsonArray(emptyList())),
        )
        runCurrent()
        assertTrue(h.session.boardFresh.value)

        // Disconnect resets boardFresh to false.
        computer.cancel(1001)
        runCurrent()
        assertFalse(h.session.boardFresh.value)
    }

    @Test fun onIdentityChangedFiresOnWrongMacInDialOrWelcome() = runTest {
        var identityChanges = 0
        val h = harness()
        h.session.onIdentityChanged = { identityChanges += 1 }
        h.dials += { throw PhoneError.WrongMac }
        val computer = h.computer()
        h.session.start()
        runCurrent()
        assertEquals(1, identityChanges)

        // Also fires when welcome rejects homeNumber / takeover.
        advanceTimeBy(30_000)
        runCurrent()
        computer.frame("t" to "welcome", "epoch" to "e1", "seq" to 0, "catchUp" to "reload", "access" to "full", "homeNumber" to 2, "protocolVersion" to PhoneContract.version)
        runCurrent()
        h.answer(computer)
        val computer2 = h.computer()
        computer.cancel(1001)
        runCurrent()
        computer2.frame("t" to "welcome", "epoch" to "e1", "seq" to 0, "catchUp" to "reload", "access" to "full", "homeNumber" to 1, "protocolVersion" to PhoneContract.version)
        runCurrent()
        assertEquals(2, identityChanges)
    }

    @Test fun allProjectsNilFocusRefreshesLastTurnOnScopedUserTurnAndReply() = runTest {
        val h = harness()
        val board = PhoneJson.obj(
            "seq" to JsonPrimitive(1),
            "tasks" to JsonArray(emptyList()),
            "projects" to JsonArray(listOf(
                PhoneJson.obj("id" to JsonPrimitive("global"), "name" to JsonPrimitive("Global")),
                PhoneJson.obj("id" to JsonPrimitive("project/1"), "name" to JsonPrimitive("Observatory")),
            )),
        )
        val c = Computer(mapOf(PhoneRequest.`board`.raw to board))
        h.computers += c; h.dials += { c }
        h.session.start()
        runCurrent()
        c.welcome(0, "reload", changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneContract.sceneObservations))
        runCurrent()
        h.answer(c)
        assertNull(h.session.projectFocus.value)
        var offset = c.invokes.size

        // Scoped user_turn while in All projects (nil focus) must refresh aggregate lastTurn.
        c.frame("t" to "push", "seq" to 1, "channel" to "inf:event", "payload" to PhoneJson.obj(
            "type" to JsonPrimitive("user_turn"),
            "projectId" to JsonPrimitive("project/1"),
        ))
        runCurrent()
        val turnReq1 = c.invokes.drop(offset).singleOrNull { it["channel"].text == PhoneRequest.`lastTurn`.raw }
        assertTrue("All projects must refresh lastTurn on scoped user_turn", turnReq1 != null)
        assertTrue(turnReq1!!["args"].list.isEmpty())
        c.frame("t" to "result", "id" to turnReq1["id"].whole, "ok" to true, "value" to PhoneJson.obj(
            "askId" to JsonPrimitive("a1"), "userText" to JsonPrimitive("Hello"), "projectId" to JsonPrimitive("project/1"),
        ))
        runCurrent()
        offset = c.invokes.size

        // Scoped firstmate_reply while in All projects (nil focus) must refresh aggregate lastTurn.
        c.frame("t" to "push", "seq" to 2, "channel" to "inf:event", "payload" to PhoneJson.obj(
            "type" to JsonPrimitive("firstmate_reply"),
            "projectId" to JsonPrimitive("project/1"),
        ))
        runCurrent()
        assertTrue(
            "All projects must refresh lastTurn on scoped firstmate_reply",
            c.invokes.drop(offset).any { it["channel"].text == PhoneRequest.`lastTurn`.raw },
        )
    }

    @Test fun focusedProjectIgnoresOtherProjectReplyAndBusySupersede() = runTest {
        val h = harness()
        val board = PhoneJson.obj(
            "seq" to JsonPrimitive(1),
            "tasks" to JsonArray(emptyList()),
            "projects" to JsonArray(listOf(
                PhoneJson.obj("id" to JsonPrimitive("project/1"), "name" to JsonPrimitive("Observatory")),
                PhoneJson.obj("id" to JsonPrimitive("project/2"), "name" to JsonPrimitive("Harbor")),
            )),
        )
        val c = Computer(mapOf(PhoneRequest.`board`.raw to board))
        h.computers += c; h.dials += { c }
        h.session.start()
        runCurrent()
        c.welcome(0, "reload", changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneContract.sceneObservations))
        runCurrent()
        h.answer(c)

        h.session.setProjectFocus("project/1")
        runCurrent()
        // Answer lastTurn for project/1, leave conversationState pending for project/1.
        val p1Turn = c.invokes.last { it["channel"].text == PhoneRequest.`lastTurn`.raw }
        val p1State = c.invokes.last { it["channel"].text == PhoneRequest.`conversationState`.raw }
        c.frame("t" to "result", "id" to p1Turn["id"].whole, "ok" to true, "value" to PhoneJson.obj(
            "askId" to JsonPrimitive("a1"), "userText" to JsonPrimitive("P1 ask"), "projectId" to JsonPrimitive("project/1"),
        ))
        runCurrent()
        val offset = c.invokes.size

        // Reply and busy event for project/2 must NOT refresh project/1 or supersede project/1's pending state read!
        c.frame("t" to "push", "seq" to 1, "channel" to "inf:event", "payload" to PhoneJson.obj(
            "type" to JsonPrimitive("firstmate_reply"),
            "projectId" to JsonPrimitive("project/2"),
        ))
        c.frame("t" to "push", "seq" to 2, "channel" to "inf:event", "payload" to PhoneJson.obj(
            "type" to JsonPrimitive("firstmate_state"),
            "projectId" to JsonPrimitive("project/2"),
            "busy" to JsonPrimitive(true),
        ))
        runCurrent()
        assertTrue(c.invokes.drop(offset).none { it["channel"].text == PhoneRequest.`lastTurn`.raw })
        assertFalse(h.session.firstmateBusy.value)

        // Now project/1's outstanding conversationState read returns busy=true -> must still be applied (not superseded)!
        c.frame("t" to "result", "id" to p1State["id"].whole, "ok" to true, "value" to PhoneJson.obj("busy" to JsonPrimitive(true)))
        runCurrent()
        assertTrue(h.session.firstmateBusy.value)
    }

    @Test fun aggregateBusyRereadsWhenOneProjectBecomesIdle() = runTest {
        val h = harness()
        val board = PhoneJson.obj(
            "seq" to JsonPrimitive(1),
            "tasks" to JsonArray(emptyList()),
            "projects" to JsonArray(listOf(
                PhoneJson.obj("id" to JsonPrimitive("project/1"), "name" to JsonPrimitive("Observatory")),
                PhoneJson.obj("id" to JsonPrimitive("project/2"), "name" to JsonPrimitive("Harbor")),
            )),
        )
        val c = Computer(mapOf(PhoneRequest.`board`.raw to board))
        h.computers += c; h.dials += { c }
        h.session.start()
        runCurrent()
        c.welcome(0, "reload", changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneContract.sceneObservations))
        runCurrent()
        h.answer(c)
        val offset = c.invokes.size

        // project/1 becomes busy -> aggregate is busy.
        c.frame("t" to "push", "seq" to 1, "channel" to "inf:event", "payload" to PhoneJson.obj(
            "type" to JsonPrimitive("firstmate_state"),
            "projectId" to JsonPrimitive("project/1"),
            "busy" to JsonPrimitive(true),
        ))
        runCurrent()
        assertTrue(h.session.firstmateBusy.value)

        // project/1 becomes idle while project/2 might still work -> must re-read aggregate conversationState, not blindly set false!
        c.frame("t" to "push", "seq" to 2, "channel" to "inf:event", "payload" to PhoneJson.obj(
            "type" to JsonPrimitive("firstmate_state"),
            "projectId" to JsonPrimitive("project/1"),
            "busy" to JsonPrimitive(false),
        ))
        runCurrent()
        val stateReq = c.invokes.drop(offset).singleOrNull { it["channel"].text == PhoneRequest.`conversationState`.raw }
        assertTrue("Expected aggregate conversationState re-read when scoped project becomes idle", stateReq != null)
        assertTrue(stateReq!!["args"].list.isEmpty())
        c.frame("t" to "result", "id" to stateReq["id"].whole, "ok" to true, "value" to PhoneJson.obj("busy" to JsonPrimitive(true)))
        runCurrent()
        assertTrue(h.session.firstmateBusy.value)
    }

    @Test fun meaningfulBoardPushRefreshesWithoutUserTurnAndAvoidsLoop() = runTest {
        val h = harness()
        val board1 = PhoneJson.obj(
            "seq" to JsonPrimitive(1),
            "tasks" to JsonArray(emptyList()),
            "projects" to JsonArray(listOf(
                PhoneJson.obj("id" to JsonPrimitive("project/1"), "name" to JsonPrimitive("Observatory")),
            )),
        )
        val c = Computer(mapOf(PhoneRequest.`board`.raw to board1))
        h.computers += c; h.dials += { c }
        h.session.start()
        runCurrent()
        c.welcome(0, "reload", changes = listOf(PhoneSession.WORKSPACE_V1_CHANGE, PhoneContract.sceneObservations))
        runCurrent()
        h.answer(c)
        var offset = c.invokes.size

        // Board push adds a new task in project/1 without user_turn -> must refresh lastTurn and conversationState.
        val taskJson = PhoneJson.obj(
            "id" to JsonPrimitive("t-1"),
            "key" to JsonPrimitive("OBS-1"),
            "projectId" to JsonPrimitive("project/1"),
            "parentId" to JsonNull,
            "kind" to JsonPrimitive("work"),
            "title" to JsonPrimitive("New task"),
            "status" to JsonPrimitive("in_progress"),
            "createdAt" to JsonPrimitive(1_793_000_000_000L),
            "startPolicy" to JsonPrimitive("when-ready"),
            "blockedBy" to JsonArray(emptyList()),
            "waitingCardId" to JsonNull,
        )
        val board2 = PhoneJson.obj(
            "seq" to JsonPrimitive(2),
            "tasks" to JsonArray(listOf(taskJson)),
            "projects" to JsonArray(listOf(
                PhoneJson.obj("id" to JsonPrimitive("project/1"), "name" to JsonPrimitive("Observatory")),
            )),
        )
        c.frame("t" to "push", "seq" to 1, "channel" to "inf:tasks", "payload" to board2)
        runCurrent()
        val afterBoard2 = c.invokes.drop(offset)
        assertTrue(
            "Expected lastTurn refresh on meaningful board task change",
            afterBoard2.any { it["channel"].text == PhoneRequest.`lastTurn`.raw },
        )
        assertTrue(
            "Expected conversationState refresh on meaningful board task change",
            afterBoard2.any { it["channel"].text == PhoneRequest.`conversationState`.raw },
        )
        c.answer()
        runCurrent()
        offset = c.invokes.size

        // Identical board push (only seq bumped, no task/project change) must NOT trigger a read/push loop.
        val board3 = PhoneJson.obj(
            "seq" to JsonPrimitive(3),
            "tasks" to JsonArray(listOf(taskJson)),
            "projects" to JsonArray(listOf(
                PhoneJson.obj("id" to JsonPrimitive("project/1"), "name" to JsonPrimitive("Observatory")),
            )),
        )
        c.frame("t" to "push", "seq" to 2, "channel" to "inf:tasks", "payload" to board3)
        runCurrent()
        assertTrue(c.invokes.drop(offset).isEmpty())
    }

    private companion object {
        /** A card picture's minted name, as the computer's `cardPictures.ts` mints it. */
        const val PICTURE = "8e3f395c-0f9a1c2e4b6d8f00a1b2c3d4e5f60718.png"
    }
}
