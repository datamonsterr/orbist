package com.orbist.kit

import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonPrimitive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.ByteArrayInputStream
import java.io.File
import java.security.cert.CertificateFactory
import java.security.cert.X509Certificate
import java.util.Base64

class PhoneReconnectVectorsTest {
    private val root: JsonElement by lazy {
        val parsed = PhoneJson.parse(File(System.getProperty("infinitary.iosFixtures"), "reconnect_vectors.json").readText())
        assertEquals("orbist-reconnect-conformance/1", parsed["schema"].text)
        parsed
    }

    @Test fun pinnedIdentitySuccessAndRefusalVectors() {
        val section = root["pinned_identity"]
        val certBase64 = section["certificate_der_base64"].text!!
        val expectedPin = section["expected_pin"].text!!
        val wrongPin = section["wrong_pin"].text!!

        val certificate = CertificateFactory.getInstance("X.509")
            .generateCertificate(ByteArrayInputStream(Base64.getDecoder().decode(certBase64))) as X509Certificate
        assertEquals(expectedPin, PhonePin.of(certificate))
        assertNotEquals(wrongPin, PhonePin.of(certificate))
        assertTrue(JoinLink.validKey(expectedPin))

        for (entry in section["valid_join_links"].list) {
            val link = JoinLink.parse(entry["link"].text!!)
            assertEquals(entry["expected_kind"].text, link.kind)
            assertEquals(entry["expected_pin"].text, link.pin)
            assertEquals(entry["expected_code"].text, link.code)
            assertEquals(entry["expected_addresses"].list.mapNotNull { it.text }, link.addresses)
            assertEquals(entry["expected_routes"].list.mapNotNull { it.text }, link.routes)
            assertEquals(entry["expected_pair_url"].text, JoinLink.url(link.addresses.first(), PhoneContract.pairPath))
            assertEquals(entry["expected_ws_url"].text, JoinLink.url(link.addresses.first(), PhoneContract.connectionPath, websocket = true))
        }

        for (entry in section["refused_join_links"].list) {
            val text = entry["link"].text!!
            val expectedClass = when (entry["error_kind"].text) {
                "damaged" -> PhoneError.DamagedLink::class.java
                "unsupported" -> PhoneError.UnsupportedLink::class.java
                else -> throw AssertionError("Unexpected error_kind: ${entry["error_kind"].text}")
            }
            assertThrows(entry["name"].text, expectedClass) { JoinLink.parse(text) }
        }

        for (address in section["refused_addresses"].list.mapNotNull { it.text }) {
            assertThrows(address, PhoneError.DamagedLink::class.java) {
                JoinLink.url(address, PhoneContract.pairPath)
            }
        }
    }

    @Test fun framingContractPartsAndUtf8Limits() {
        val section = root["framing"]
        assertEquals(PhoneContract.maxFrameBytes, section["max_frame_bytes"].whole)

        val contractFrames = section["contract_frames"]
        for (entry in contractFrames["valid"].list) {
            val raw = entry["raw"].text!!
            val reads = mutableMapOf<Int, String>()
            val id = entry["id"].whole
            val readChannel = entry["read_channel"].text
            if (id != null && readChannel != null) reads[id] = readChannel
            val frame = PhoneFrame.read(raw, reads)
            assertEquals(entry["kind"].text, frame.kind)
            entry["board_seq"].whole?.let { expectedSeq ->
                val board = frame.board()
                assertEquals(expectedSeq, board.seq)
                assertEquals(entry["task_ids"].list.mapNotNull { it.text }, board.tasks.map { it.id })
            }
            val deltaBase = entry["delta_base_seq"].whole
            val deltaSeq = entry["delta_seq"].whole
            if (deltaBase != null && deltaSeq != null) {
                val delta = frame.delta()
                assertEquals(deltaBase, delta.baseSeq)
                assertEquals(deltaSeq, delta.seq)
            }
        }

        for (entry in contractFrames["refused_wire"].list) {
            val name = entry["name"].text!!
            val raw = entry["raw"].text!!
            if (name == "not_json" || name == "array_not_object") {
                assertThrows(name, PhoneError.InvalidReply::class.java) { PhoneFrame.read(raw, emptyMap()) }
            }
        }

        for (entry in contractFrames["refused_payload_decode"].list) {
            val raw = entry["raw"].text!!
            val channel = entry["channel"].text!!
            val frame = PhoneFrame.read(raw, emptyMap())
            when (channel) {
                "inf:tasks" -> assertThrows(entry["name"].text, PhoneError.InvalidReply::class.java) { frame.board() }
                "inf:tasks:delta" -> assertThrows(entry["name"].text, PhoneError.InvalidReply::class.java) { frame.delta() }
            }
        }

        val frameParts = section["frame_parts"]
        for (entry in frameParts["valid"].list) {
            val parts = PhoneParts()
            entry["header"].text?.let { assertNull(parts.read(it)) }
            val pieces = entry["pieces"].list.mapNotNull { it.text }
            for (piece in pieces.dropLast(1)) assertNull(parts.read(piece))
            val expected = entry["expected"].text!!
            assertEquals(expected, parts.read(pieces.last()))
            assertEquals(entry["expected_utf8_bytes"].whole, expected.toByteArray(Charsets.UTF_8).size)
        }

        for (entry in frameParts["refused"].list) {
            val parts = PhoneParts()
            val messages = entry["messages"].list.mapNotNull { it.text }
            assertThrows(entry["name"].text, PhoneError.InvalidReply::class.java) {
                for (message in messages) parts.read(message)
            }
        }

        for (entry in section["utf8_byte_limits"].list) {
            val text = entry["text"].text!!
            val limit = entry["limit"].whole!!
            val expected = entry["over_limit"].bool!!
            assertEquals(text, expected, overLimit(text, limit))
        }
    }

    @Test fun pathPrecedenceTailscaleAndStandbys() {
        val section = root["path_precedence"]
        assertEquals(PhoneTailscaleRoutePolicy.TAILSCALE_LEAD_MS, section["tailscale_lead_ms"].whole!!.toLong())

        for (entry in section["is_private_cases"].list) {
            val address = entry["address"].text!!
            assertEquals(address, entry["expected"].bool!!, PhoneAddresses.isPrivate(address))
        }

        for (entry in section["is_tailscale_cases"].list) {
            val address = entry["address"].text!!
            assertEquals(address, entry["expected"].bool!!, PhoneTailscaleRoutePolicy.isTailscaleAddress(address))
        }

        for (entry in section["preferred_cases"].list) {
            val input = entry["input"].list.mapNotNull { it.text }
            val expected = entry["expected"].list.mapNotNull { it.text }
            val expectedTs = entry["expected_tailscale"].list.mapNotNull { it.text }
            assertEquals(expected, PhoneAddresses.preferred(input))
            assertEquals(expectedTs, PhoneTailscaleRoutePolicy.tailscaleAddresses(input))
        }

        val standbySection = section["standby_list_filtering"]
        val standbys = PhoneStandby.list(standbySection["raw"])!!
        assertEquals(standbySection["expected_ids"].list.mapNotNull { it.text }, standbys.map { it.deviceId })
        assertEquals(standbySection["expected_first_listens"].list.mapNotNull { it.text }, standbys.first().listens)
    }

    @Test fun cursorGenerationFencingAndBoardDeltas() {
        val section = root["cursor_and_generation"]
        val fencing = section["generation_fencing"]
        val initial = fencing["initial_mac"]
        val baseAddresses = initial["addresses"].list.mapNotNull { it.text }
        val basePin = initial["pin"].text!!
        val baseDeviceId = initial["deviceID"].text!!
        val baseName = initial["name"].text!!

        for (entry in fencing["cases"].list) {
            val knownNumber = entry["known_home_number"].whole
            val knownTakeOver = entry["known_takeover"].text
            val welcomeNumber = entry["welcome_home_number"].whole
            val welcomeTakeOver = entry["welcome_takeover"].text
            val expectedAccepted = entry["accepted"].bool!!
            val expectedSecondHome = entry["second_home"].bool!!

            val mac = JoinedMac(baseAddresses, basePin, baseDeviceId, baseName, homeNumber = knownNumber, takeOver = knownTakeOver)
            val fields = mutableMapOf<String, JsonElement>(
                "t" to JsonPrimitive("welcome"),
                "epoch" to JsonPrimitive("e1"),
                "seq" to JsonPrimitive(1),
                "catchUp" to JsonPrimitive("reload"),
            )
            if (welcomeNumber != null) fields["homeNumber"] = JsonPrimitive(welcomeNumber)
            if (welcomeTakeOver != null) fields["takeOver"] = JsonPrimitive(welcomeTakeOver)
            val frame = kotlinx.serialization.json.JsonObject(fields)

            val staleNumber = knownNumber != null && (welcomeNumber == null || welcomeNumber < knownNumber)
            val secondHome = PhoneTakeOver.secondHome(frame, mac)
            assertEquals(entry["name"].text, expectedSecondHome, secondHome)
            assertEquals(entry["name"].text, expectedAccepted, !staleNumber && !secondHome)

            if (expectedAccepted && knownNumber != null && welcomeNumber != null && welcomeNumber > knownNumber && welcomeTakeOver == null) {
                assertNull(PhoneTakeOver.welcomed(mac, frame)!!.takeOver)
            }
        }

        val deltas = section["board_deltas"]
        val baseBoard = PhoneBoard.read(deltas["base_board"]!!)
        val contiguous = PhoneBoardDelta.read(deltas["contiguous_delta"]!!)
        val stale = PhoneBoardDelta.read(deltas["stale_delta"]!!)
        val gap = PhoneBoardDelta.read(deltas["gap_delta"]!!)

        val afterContiguous = baseBoard.applying(contiguous)!!
        assertEquals(deltas["expected_after_contiguous_seq"].whole, afterContiguous.seq)
        assertEquals(deltas["expected_after_contiguous_task_ids"].list.mapNotNull { it.text }, afterContiguous.tasks.map { it.id })

        val afterStale = baseBoard.applying(stale)!!
        assertEquals(deltas["expected_after_stale_seq"].whole, afterStale.seq)
        assertEquals(deltas["expected_after_stale_task_ids"].list.mapNotNull { it.text }, afterStale.tasks.map { it.id })

        assertNull(baseBoard.applying(gap))
        assertEquals(deltas["expected_after_contiguous_seq"].whole, baseBoard.applying(listOf(stale, contiguous))!!.seq)
        assertNull(baseBoard.applying(listOf(contiguous, gap)))
    }
}
