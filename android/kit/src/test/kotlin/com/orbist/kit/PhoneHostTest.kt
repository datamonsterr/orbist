package com.orbist.kit

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import kotlinx.serialization.json.JsonPrimitive
import okhttp3.tls.HeldCertificate
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeNotNull
import org.junit.Test
import java.io.File
import java.nio.file.Files

class PhoneHostTest {
    private fun identity() = object : PhoneIdentity {
        private val held = HeldCertificate.Builder().ecdsa256().commonName("phone").build()
        override val privateKey = held.keyPair.private
        override val certificate = held.certificate
    }

    private suspend fun pair(link: JoinLink, phone: PhoneIdentity): JoinedMac {
        val transport = PinnedTransport(link.pin, phone, PinnedTransport.Purpose.Pairing)
        return try {
            transport.pair(link, "Android")
        } finally {
            transport.close()
        }
    }

    @Test fun pairMessageAndAnswerCard() {
        val binary = System.getenv("ORBIST_PHONE_HOST")
        assumeNotNull(binary)
        EnglishWords.use()
        val dir = Files.createTempDirectory("orbist-phone-").toFile()
        val invite = dir.resolve("invite")
        try {
            val host = ProcessBuilder(binary, "--bind", "127.0.0.1:0", "--state", dir.path, "--link-file", invite.path)
                .redirectError(ProcessBuilder.Redirect.DISCARD).start()
            try {
                runBlocking {
                    withTimeout(30_000) {
                        val link = invitation(host, invite)
                        val input = host.outputStream.bufferedWriter()
                        roundTrip(link) { line ->
                            input.write("$line\n")
                            input.flush()
                        }
                    }
                }
            } finally {
                host.destroyForcibly().waitFor()
            }
        } finally {
            check(dir.deleteRecursively())
        }
    }

    private suspend fun invitation(host: Process, invite: File): JoinLink {
        val output = host.inputStream.bufferedReader()
        while (!output.ready()) {
            check(host.isAlive) { "Mobile host exited before listening" }
            delay(20)
        }
        val address = output.readLine().removePrefix("listening ")
        val link = JoinLink.parse(invite.readText())
        check(invite.delete())
        check(address.startsWith("127.0.0.1:") && link.routes == listOf(address))
        return link
    }

    private suspend fun CoroutineScope.roundTrip(link: JoinLink, command: (String) -> Unit) {
        val phone = identity()
        val wrong = link.copy(pin = "A".repeat(43))
        assertTrue(runCatching { pair(wrong, phone) }.exceptionOrNull() is PhoneError.WrongMac)
        val mac = pair(link, phone)
        val replay = runCatching { pair(link, identity()) }.exceptionOrNull()
        assertTrue(replay is PhoneError.Refused && replay.reason == PhoneMessages.phonePairLinkSpent())

        val session = PhoneSession(mac, PinnedDialer({ mac.pin }, phone), this)
        session.start()
        try {
            session.reach.first { it == PhoneReach.InReach }
            assertTrue(session.canMessage.value)
            session.change(PhoneRequest.converse, listOf(JsonPrimitive("Ready?")))
            session.lastTurn.first { it["you"].text == "Ready?" }
            command("reply Ready")
            session.lastTurn.first { it["reply"]["text"].text == "Ready" }

            command("question Ship now?")
            val card = session.cards.first { it.isNotEmpty() }.single()
            assertTrue(card.body.contains("Ship now?"))
            assertTrue(session.cardNotes)
            val id = JsonPrimitive(card.id)
            val reply = PhoneJson.parse("""
                {"text":"Looks good","answers":[],"notes":[
                    {"key":"p","kind":"paragraph","start":0,"line":1,"excerpt":"Ship now?","comment":"Today"}
                ]}
            """.trimIndent())
            session.change(PhoneCardRequest.reply, listOf(id, reply, card.submission(), JsonPrimitive(false)))
            val thread = session.threads.first { it[card.id]["messages"].list.isNotEmpty() }
            val message = thread[card.id]["messages"].list.single()
            assertEquals(reply["text"], message["text"])
            assertEquals(reply["notes"], message["notes"])

            val yes = card.actions.single { it["id"].text == "yes" }
            session.change(PhoneCardRequest.act, listOf(id, yes["id"]!!, JsonPrimitive("chrome"),
                PhoneJson.parse("""{"answers":[]}"""), card.submission()))
            session.cards.first { it.isEmpty() }
        } finally {
            session.stop()
        }
    }
}
