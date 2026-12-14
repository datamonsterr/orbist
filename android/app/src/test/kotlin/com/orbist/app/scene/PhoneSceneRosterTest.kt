package com.orbist.app.scene

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Outside issue #1384: a started work task deferred back to the backlog keeps `status == "active"` with
 * `backlogSince` set; the phone crew orbit must exclude it until it is resumed.
 */
class PhoneSceneRosterTest {
    init { SceneFixtures.install() }

    @Test
    fun deferredBacklogTasksAreExcludedFromOrbit() {
        val deferredBoard = SceneBoards.board(
            1,
            listOf(
                SceneBoards.task("live"),
                SceneBoards.task("deferred", extra = arrayOf("backlogSince" to 1000.0, "pinnedAt" to 500.0)),
                SceneBoards.task("program", extra = arrayOf("kind" to "operation", "program" to true)),
                SceneBoards.task("deferred-part", extra = arrayOf("parentId" to "program", "backlogSince" to 1000.0)),
            ),
        )
        val cache = PhoneSceneRoster.Cache()
        val roster = cache.read(deferredBoard, emptyList(), "Mac", true, 1, 1)
        val home = roster.computers.first { it.id == "home" }
        assertEquals(listOf("live"), roster.tasks.map { it.id })
        assertEquals(listOf("live"), home.tasks.map { it.id })
        assertTrue(home.pinned.isEmpty())
        assertTrue(home.programs.isEmpty())
        val motion = PhoneSceneMotion()
        val frame = motion.frame(roster, 0.0, true)
        assertEquals(listOf("live"), frame.glyphs.map { it.taskId })

        val resumedBoard = SceneBoards.board(
            2,
            listOf(
                SceneBoards.task("live"),
                SceneBoards.task("deferred"),
                SceneBoards.task("program", extra = arrayOf("kind" to "operation", "program" to true)),
                SceneBoards.task("deferred-part", extra = arrayOf("parentId" to "program")),
            ),
        )
        val resumedRoster = cache.read(resumedBoard, emptyList(), "Mac", true, 1, 2)
        val resumedHome = resumedRoster.computers.first { it.id == "home" }
        assertEquals(listOf("deferred", "deferred-part", "live"), resumedRoster.tasks.map { it.id }.sorted())
        assertEquals(listOf("program"), resumedHome.programs.map { it.id })
        val resumedFrame = motion.frame(resumedRoster, 1.0, true)
        assertEquals(setOf("live", "deferred", "deferred-part"), resumedFrame.glyphs.map { it.taskId }.toSet())
    }
}
