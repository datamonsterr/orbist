package com.orbist.kit

import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.runCurrent
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Before
import org.junit.Test

@OptIn(ExperimentalCoroutinesApi::class)
class PhoneSampleTest {
    @Before fun words() = EnglishWords.use()

    @Test fun sampleBoardIncludesObservatoryAndGardenClub() = runTest {
        val sample = PhoneSampleHome(now = 1_000_000L, wall = { 1_000_000L })
        val session = PhoneSession(
            sample.mac,
            { throw PhoneError.Unavailable },
            backgroundScope,
            sampleHome = sample,
            decoding = StandardTestDispatcher(testScheduler),
        )
        session.start()
        runCurrent()
        assertEquals(PhoneReach.InReach, session.reach.value)
        assertTrue(session.homeHasWorkspaceV1.value)
        val board = session.taskBoard.value!!
        assertEquals(listOf("p-sample", "p-observatory"), board.projects.map { it.id })
        assertEquals("Observatory", board.projects.first { it.id == "p-observatory" }.name)
        val pills = PhoneProjectFocus.pills(board, acceptEmptyProjects = true)
        assertTrue(pills.shown)
        assertEquals(listOf("p-sample", "p-observatory"), pills.projects.map { it.id })
    }

    @Test fun sampleConversationPagesTiedTimestampsFiltersAndScopesConverse() = runTest {
        var clock = 2_000_000L
        val sample = PhoneSampleHome(now = clock, wall = { clock })
        val session = PhoneSession(
            sample.mac,
            { throw PhoneError.Unavailable },
            backgroundScope,
            sampleHome = sample,
            decoding = StandardTestDispatcher(testScheduler),
        )
        session.start()
        runCurrent()

        // Two sends at the exact same timestamp in p-observatory and one in p-sample.
        session.change(
            PhoneIntent.Kind.Send("obs one", null),
            PhoneRequest.`converse`,
            listOf(PhoneJson.obj("text" to JsonPrimitive("obs one"), "focusedProjectId" to JsonPrimitive("p-observatory"))),
        )
        session.change(
            PhoneIntent.Kind.Send("obs two", null),
            PhoneRequest.`converse`,
            listOf(PhoneJson.obj("text" to JsonPrimitive("obs two"), "focusedProjectId" to JsonPrimitive("p-observatory"))),
        )
        clock += 1000L
        session.change(
            PhoneIntent.Kind.Send("gdn one", null),
            PhoneRequest.`converse`,
            listOf(PhoneJson.obj("text" to JsonPrimitive("gdn one"), "focusedProjectId" to JsonPrimitive("p-sample"))),
        )
        runCurrent()

        // Scoped last-turn for p-observatory returns obs two, not gdn one.
        session.setProjectFocus("p-observatory")
        runCurrent()
        assertEquals("obs two", session.lastTurn.value["you"].text)

        // Page p-observatory with limit 1 and tied timestamps: no omission!
        val page1 = PhoneConversationPage.read(
            session.read(
                PhoneRequest.`conversation`.raw,
                listOf(PhoneJson.obj("projectId" to JsonPrimitive("p-observatory"), "limit" to JsonPrimitive(1))),
            ),
        )
        assertEquals(listOf("obs two"), page1.rounds.map { it.you })
        assertTrue(page1.more)

        val cursor = page1.rounds.last()
        val page2 = PhoneConversationPage.read(
            session.read(
                PhoneRequest.`conversation`.raw,
                listOf(
                    PhoneJson.obj(
                        "projectId" to JsonPrimitive("p-observatory"),
                        "limit" to JsonPrimitive(1),
                        "before" to JsonObject(mapOf("at" to JsonPrimitive(cursor.at), "id" to JsonPrimitive(cursor.id))),
                    ),
                ),
            ),
        )
        assertEquals(listOf("obs one"), page2.rounds.map { it.you })
        assertFalse(page2.more)

        // Aggregate read (no projectId) includes both projects.
        val all = PhoneConversationPage.read(
            session.read(PhoneRequest.`conversation`.raw, listOf(PhoneJson.obj("limit" to JsonPrimitive(10)))),
        )
        assertEquals(listOf("gdn one", "obs two", "obs one"), all.rounds.map { it.you })

        // Absent focusedProjectId sends to global, visible in aggregate but not p-observatory.
        session.change(
            PhoneIntent.Kind.Send("global hello", null),
            PhoneRequest.`converse`,
            listOf(PhoneJson.obj("text" to JsonPrimitive("global hello"))),
        )
        val obsAfter = PhoneConversationPage.read(
            session.read(
                PhoneRequest.`conversation`.raw,
                listOf(PhoneJson.obj("projectId" to JsonPrimitive("p-observatory"), "limit" to JsonPrimitive(10))),
            ),
        )
        assertEquals(listOf("obs two", "obs one"), obsAfter.rounds.map { it.you })
    }
}
