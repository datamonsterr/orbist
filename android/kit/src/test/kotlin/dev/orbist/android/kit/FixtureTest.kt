package dev.orbist.android.kit

import java.io.File
import java.util.Base64
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertNotNull
import kotlin.test.assertNull
import kotlinx.serialization.json.Json
import kotlinx.serialization.json.jsonArray
import kotlinx.serialization.json.jsonObject
import kotlinx.serialization.json.jsonPrimitive

class FixtureTest {
    private fun read(name: String) =
        Json.parseToJsonElement(
            File(requireNotNull(System.getProperty("fixtures"))).resolve(name).readText(),
        )

    private fun types(name: String) = read(name).jsonArray.map { Frame.read(it).type }

    private val sealed =
        read("push.json").jsonObject.getValue("sealed").jsonArray.map { it.jsonObject }

    @Test
    fun requestsAreTheOnesThePhoneSends() {
        assertEquals(
            listOf(
                "join", "hello", "view", "watch", "answer", "decide", "message",
                "steer", "stop", "continue", "push", "push", "leave",
            ),
            types("requests.json"),
        )
    }

    @Test
    fun repliesAreTheOnesTheComputerGives() {
        assertEquals(
            listOf(
                "welcome", "view", "done", "accepted", "push_kept",
                "refused", "refused", "refused", "refused",
            ),
            types("replies.json"),
        )
    }

    @Test
    fun everySealedPushOpensToItsPayload() {
        assertEquals(true, sealed.isNotEmpty())
        for (case in sealed) {
            val opened = PushSeal.open(
                case.getValue("key").jsonPrimitive.content,
                case.getValue("sealed").jsonPrimitive.content,
            )
            assertEquals(Frame.read(case.getValue("payload")), assertNotNull(opened))
        }
    }

    @Test
    fun aChangedOrForeignSealStaysShut() {
        val case = sealed.first()
        val key = case.getValue("key").jsonPrimitive.content
        val text = case.getValue("sealed").jsonPrimitive.content
        val changed = Base64.getUrlDecoder().decode(text)
        changed[changed.lastIndex] = (changed.last().toInt() xor 1).toByte()
        val other = Base64.getUrlEncoder().withoutPadding().encodeToString(ByteArray(32))

        assertNull(PushSeal.open(key, Base64.getUrlEncoder().withoutPadding().encodeToString(changed)))
        assertNull(PushSeal.open(other, text))
    }
}
