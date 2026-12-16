package com.orbist.app

import com.orbist.kit.CachedConversationRound
import com.orbist.kit.OutboxEntry
import com.orbist.kit.OutboxEntryStatus
import com.orbist.kit.OutboxProject
import com.orbist.kit.OutboxReadResult
import com.orbist.kit.OutboxScope
import com.orbist.kit.OutboxSnapshot
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.async
import kotlinx.coroutines.awaitAll
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.io.File
import java.security.UnrecoverableKeyException
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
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

    @Test fun deleteKeepsPurgeMarkerAndFailsWhenDataOrStagedCannotBeDeleted() = runTest {
        val dir = folder.newFolder()
        val store = PhoneOutboxStore(dir, MemoryKeyProvider())
        val base = PhoneOutboxStore.baseNameFor(hostPin, phonePin)
        val sealedDir = File(dir, "$base.sealed").apply { mkdirs() }
        File(sealedDir, "unremovable").writeText("locked")

        var deleteFailed = false
        try {
            store.delete(hostPin, phonePin)
        } catch (_: Exception) {
            deleteFailed = true
        }
        assertTrue(deleteFailed)
        assertTrue(File(dir, "$base.purging").exists())

        // Read must also fail closed and keep the purge marker until deletion succeeds.
        val blockedRead = store.read(hostPin, phonePin)
        assertTrue(blockedRead is OutboxReadResult.LockedOrCorrupt)
        assertTrue(File(dir, "$base.purging").exists())

        // Once the obstacle is cleared, next read completes the purge cleanly.
        File(sealedDir, "unremovable").delete()
        assertEquals(OutboxReadResult.Missing, store.read(hostPin, phonePin))
        assertFalse(sealedDir.exists())
        assertFalse(File(dir, "$base.purging").exists())
    }

    @Test fun interruptedPurgeAlsoCleansStagedBytesAndNeverRevives() = runTest {
        val dir = folder.newFolder()
        val store = PhoneOutboxStore(dir, MemoryKeyProvider())
        store.write(hostPin, phonePin, sampleSnapshot())
        val base = PhoneOutboxStore.baseNameFor(hostPin, phonePin)
        File(dir, "$base.sealed.new").writeBytes(byteArrayOf(1, 2, 3))
        File(dir, "$base.purging").writeText("1")

        assertEquals(OutboxReadResult.Missing, store.read(hostPin, phonePin))
        assertFalse(File(dir, "$base.sealed").exists())
        assertFalse(File(dir, "$base.sealed.new").exists())
        assertFalse(File(dir, "$base.purging").exists())
    }

    @Test fun lockedKeyStoreReadAndWriteFailClosedWithoutLeakingRawExceptions() = runTest {
        val dir = folder.newFolder()
        val lockedKeys = object : PhoneOutboxStore.KeyProvider {
            override fun existingKey(): SecretKey? {
                throw UnrecoverableKeyException("Keymaster blob /data/misc/keystore/user_0/secret_alias")
            }

            override fun getOrCreateKey(): SecretKey {
                throw UnrecoverableKeyException("Keymaster blob /data/misc/keystore/user_0/secret_alias")
            }
        }
        val store = PhoneOutboxStore(dir, lockedKeys)
        var thrownMessage: String? = null
        try {
            store.write(hostPin, phonePin, sampleSnapshot())
        } catch (e: Exception) {
            thrownMessage = e.message
        }
        val message = thrownMessage
        assertTrue(message != null)
        assertFalse(message!!.contains("Keymaster"))
        assertFalse(message.contains("/data/misc/keystore"))
    }

    @Test fun lockedKeyStoreIsNotTreatedAsMissingAndNeverRotatesKey() = runTest {
        val dir = folder.newFolder()
        val originalKey = MemoryKeyProvider.generateAes256()
        var locked = false
        val generateCalls = AtomicInteger(0)

        val backend = object : PhoneOutboxStore.KeyStoreBackend {
            var present = true
            override fun containsAlias(alias: String): Boolean = present
            override fun getSecretKey(alias: String): SecretKey? {
                if (locked) throw UnrecoverableKeyException("Keystore locked /dev/keymaster")
                return if (present) originalKey else null
            }
            override fun generateSecretKey(alias: String): SecretKey {
                generateCalls.incrementAndGet()
                present = true
                return MemoryKeyProvider.generateAes256()
            }
        }
        val provider = PhoneOutboxStore.KeyStoreKeyProvider(backend)
        val store = PhoneOutboxStore(dir, provider)
        val snap = sampleSnapshot()
        store.write(hostPin, phonePin, snap)

        // KeyStore locks: both read and write must fail closed without rotating the existing key.
        locked = true
        assertTrue(store.read(hostPin, phonePin) is OutboxReadResult.LockedOrCorrupt)
        var writeFailed = false
        try {
            store.write("other-host", "other-phone", sampleSnapshot("other-host", "other-phone"))
        } catch (e: Exception) {
            writeFailed = true
            assertFalse((e.message ?: "").contains("keymaster"))
        }
        assertTrue(writeFailed)
        assertEquals(0, generateCalls.get())

        // Once unlocked, original key still decrypts the original snapshot.
        locked = false
        assertEquals(OutboxReadResult.Loaded(snap), store.read(hostPin, phonePin))
    }

    @Test fun concurrentHomesCreateSharedKeyOnceWithoutRace() = runTest {
        val dir = folder.newFolder()
        val generateCalls = AtomicInteger(0)
        val startGate = CountDownLatch(1)
        val enteredCount = AtomicInteger(0)

        val backend = object : PhoneOutboxStore.KeyStoreBackend {
            @Volatile var stored: SecretKey? = null
            override fun containsAlias(alias: String): Boolean = stored != null
            override fun getSecretKey(alias: String): SecretKey? = stored
            override fun generateSecretKey(alias: String): SecretKey {
                generateCalls.incrementAndGet()
                return MemoryKeyProvider.generateAes256().also { stored = it }
            }
        }
        val provider = PhoneOutboxStore.KeyStoreKeyProvider(backend)
        val storeA = PhoneOutboxStore(dir, provider)
        val storeB = PhoneOutboxStore(dir, provider)
        val snapA = sampleSnapshot("host-a", "phone-a")
        val snapB = sampleSnapshot("host-b", "phone-b")

        val jobs = listOf(
            async(Dispatchers.IO) {
                if (enteredCount.incrementAndGet() == 2) startGate.countDown()
                startGate.await(5, TimeUnit.SECONDS)
                storeA.write("host-a", "phone-a", snapA)
            },
            async(Dispatchers.IO) {
                if (enteredCount.incrementAndGet() == 2) startGate.countDown()
                startGate.await(5, TimeUnit.SECONDS)
                storeB.write("host-b", "phone-b", snapB)
            },
        )
        jobs.awaitAll()

        assertEquals(1, generateCalls.get())
        assertEquals(OutboxReadResult.Loaded(snapA), storeA.read("host-a", "phone-a"))
        assertEquals(OutboxReadResult.Loaded(snapB), storeB.read("host-b", "phone-b"))
    }
}
