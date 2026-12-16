package com.orbist.app

import com.orbist.kit.CachedConversationRound
import com.orbist.kit.OutboxEntry
import com.orbist.kit.OutboxEntryStatus
import com.orbist.kit.OutboxProject
import com.orbist.kit.OutboxReadResult
import com.orbist.kit.OutboxScope
import com.orbist.kit.OutboxSnapshot
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey

class PhoneOutboxStoreTest {
    @get:Rule val folder = TemporaryFolder()

    private class MemoryKeyProvider(var key: SecretKey? = generateAes256()) : PhoneOutboxStore.KeyProvider {
        override fun existingKey(): SecretKey? = key
        override fun getOrCreateKey(): SecretKey = key ?: generateAes256().also { key = it }

        companion object {
            fun generateAes256(): SecretKey = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()
        }
    }

    private val hostPin = "host-pin-alpha"
    private val phonePin = "phone-pin-beta"

    private fun sampleSnapshot(host: String = hostPin, phone: String = phonePin) = OutboxSnapshot(
        hostPin = host,
        phonePin = phone,
        pairingId = "pairing-123",
        offlineQueueAllowed = true,
        lastContactAtMs = 42_000L,
        projects = listOf(OutboxProject("p1", "P1", "Project One")),
        pending = listOf(
            OutboxEntry("uuid-1", "private user ask", OutboxScope.Project("p1"), 1_000L, OutboxEntryStatus.Queued),
        ),
        cachedRounds = mapOf(
            "global" to listOf(CachedConversationRound("r1", 900L, "hello", "world")),
        ),
    )

    @Test fun usesDedicatedKeystoreAliasDistinctFromCardAlerts() {
        assertNotEquals("orbist-card-alerts", PhoneOutboxStore.KEY_ALIAS)
        assertEquals("orbist-phone-outbox", PhoneOutboxStore.KEY_ALIAS)
    }

    @Test fun encryptsAtRestAndRoundTripsForMatchingIdentity() = runTest {
        val dir = folder.newFolder()
        val store = PhoneOutboxStore(dir, MemoryKeyProvider())
        val snap = sampleSnapshot()

        store.write(hostPin, phonePin, snap)
        val files = dir.listFiles()?.toList().orEmpty()
        assertEquals(1, files.size)
        assertFalse(files.any { it.name.endsWith(".new") })
        // Ciphertext on disk must not contain plaintext ask text
        val raw = files.single().readBytes().decodeToString()
        assertFalse(raw.contains("private user ask"))

        val read = store.read(hostPin, phonePin)
        assertEquals(OutboxReadResult.Loaded(snap), read)
    }

    @Test fun aadMismatchOrWrongPinFailsClosedWithoutDeletingFile() = runTest {
        val dir = folder.newFolder()
        val keys = MemoryKeyProvider()
        val store = PhoneOutboxStore(dir, keys)
        store.write(hostPin, phonePin, sampleSnapshot())

        val sealedFile = dir.listFiles()!!.single()
        val otherFile = File(dir, PhoneOutboxStore.fileNameFor("other-host", phonePin))
        sealedFile.copyTo(otherFile)

        val read = store.read("other-host", phonePin)
        assertTrue(read is OutboxReadResult.LockedOrCorrupt)
        assertTrue(otherFile.exists())
    }

    @Test fun corruptCiphertextDoesNotSilentlyDeleteFile() = runTest {
        val dir = folder.newFolder()
        val store = PhoneOutboxStore(dir, MemoryKeyProvider())
        store.write(hostPin, phonePin, sampleSnapshot())

        val sealedFile = dir.listFiles()!!.single()
        val bytes = sealedFile.readBytes()
        bytes[bytes.lastIndex] = (bytes.lastIndex.toByte().toInt() xor 0xFF).toByte()
        sealedFile.writeBytes(bytes)

        val read = store.read(hostPin, phonePin)
        assertTrue(read is OutboxReadResult.LockedOrCorrupt)
        assertTrue(sealedFile.exists())
    }

    @Test fun missingKeyFailsClosedWithoutDeletingFile() = runTest {
        val dir = folder.newFolder()
        val keys = MemoryKeyProvider()
        val store = PhoneOutboxStore(dir, keys)
        store.write(hostPin, phonePin, sampleSnapshot())

        val sealedFile = dir.listFiles()!!.single()
        keys.key = null

        val read = store.read(hostPin, phonePin)
        assertTrue(read is OutboxReadResult.LockedOrCorrupt)
        assertTrue(sealedFile.exists())
    }

    @Test fun interruptedPurgeMarkerCompletesDeletionOnNextRead() = runTest {
        val dir = folder.newFolder()
        val store = PhoneOutboxStore(dir, MemoryKeyProvider())
        store.write(hostPin, phonePin, sampleSnapshot())

        // Simulate crash after writing purge marker before deleting sealed file
        val base = PhoneOutboxStore.baseNameFor(hostPin, phonePin)
        File(dir, "$base.purging").writeText("1")

        val read = store.read(hostPin, phonePin)
        assertEquals(OutboxReadResult.Missing, read)
        assertFalse(File(dir, "$base.sealed").exists())
        assertFalse(File(dir, "$base.purging").exists())
    }
}
