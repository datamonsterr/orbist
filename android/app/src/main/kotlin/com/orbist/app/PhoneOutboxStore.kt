package com.orbist.app

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import com.orbist.kit.OutboxReadResult
import com.orbist.kit.OutboxSnapshot
import com.orbist.kit.OutboxStorage
import com.orbist.kit.PhoneJson
import java.io.File
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.security.GeneralSecurityException
import java.security.KeyStore
import java.security.MessageDigest
import java.security.UnrecoverableKeyException
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Per-(hostPin, phonePin) encrypted storage in the app's no-backup directory, sealed with AES-256-GCM under a
 * dedicated Android Keystore key ([KEY_ALIAS]) and authenticated with `(hostPin, phonePin)` AAD.
 * Corrupt or unreadable files fail closed and are never silently deleted.
 */
class PhoneOutboxStore(
    private val folder: File,
    private val keys: KeyProvider = AndroidKeyStoreKeyProvider,
) : OutboxStorage {

    interface KeyProvider {
        fun existingKey(): SecretKey?
        fun getOrCreateKey(): SecretKey
    }

    object AndroidKeyStoreKeyProvider : KeyProvider {
        private fun store(): KeyStore = KeyStore.getInstance(KeystoreKey.STORE).apply { load(null) }

        override fun existingKey(): SecretKey? = try {
            (store().getEntry(KEY_ALIAS, null) as? KeyStore.SecretKeyEntry)?.secretKey
        } catch (_: UnrecoverableKeyException) {
            null
        }

        override fun getOrCreateKey(): SecretKey = existingKey()
            ?: KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KeystoreKey.STORE).run {
                init(
                    KeyGenParameterSpec.Builder(
                        KEY_ALIAS,
                        KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
                    )
                        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                        .setKeySize(256)
                        .build(),
                )
                generateKey()
            }
    }

    override suspend fun read(hostPin: String, phonePin: String): OutboxReadResult {
        val base = baseNameFor(hostPin, phonePin)
        val file = File(folder, "$base.sealed")
        val staged = File(folder, "$base.sealed.new")
        val purging = File(folder, "$base.purging")

        // Complete an interrupted purge before reading any stale data.
        if (purging.exists()) {
            file.delete()
            staged.delete()
            purging.delete()
            return OutboxReadResult.Missing
        }
        if (!file.exists()) return OutboxReadResult.Missing

        val bytes = try {
            file.readBytes()
        } catch (_: Exception) {
            return OutboxReadResult.LockedOrCorrupt("Outbox file unreadable")
        }
        val key = try {
            keys.existingKey()
        } catch (_: Exception) {
            null
        }
        if (key == null) return OutboxReadResult.LockedOrCorrupt("Outbox key unavailable")
        if (bytes.size <= NONCE_BYTES) return OutboxReadResult.LockedOrCorrupt("Outbox file truncated")

        return try {
            val cipher = Cipher.getInstance(CIPHER).apply {
                init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, bytes, 0, NONCE_BYTES))
                updateAAD(aadFor(hostPin, phonePin))
            }
            val plain = cipher.doFinal(bytes, NONCE_BYTES, bytes.size - NONCE_BYTES)
            val snapshot = PhoneJson.format.decodeFromString(OutboxSnapshot.serializer(), plain.decodeToString())
            if (snapshot.hostPin != hostPin || snapshot.phonePin != phonePin) {
                OutboxReadResult.LockedOrCorrupt("Outbox identity mismatch")
            } else {
                OutboxReadResult.Loaded(snapshot)
            }
        } catch (_: AEADBadTagException) {
            OutboxReadResult.LockedOrCorrupt("Outbox authentication failed")
        } catch (_: GeneralSecurityException) {
            OutboxReadResult.LockedOrCorrupt("Outbox decryption failed")
        } catch (_: Exception) {
            OutboxReadResult.LockedOrCorrupt("Outbox data corrupt")
        }
    }

    override suspend fun write(hostPin: String, phonePin: String, snapshot: OutboxSnapshot) {
        if (!folder.exists()) folder.mkdirs()
        val base = baseNameFor(hostPin, phonePin)
        val file = File(folder, "$base.sealed")
        val staged = File(folder, "$base.sealed.new")

        val key = keys.getOrCreateKey()
        val payload = PhoneJson.format.encodeToString(OutboxSnapshot.serializer(), snapshot).encodeToByteArray()
        val cipher = Cipher.getInstance(CIPHER).apply {
            init(Cipher.ENCRYPT_MODE, key)
            updateAAD(aadFor(hostPin, phonePin))
        }
        val sealed = cipher.iv + cipher.doFinal(payload)
        staged.writeBytes(sealed)
        try {
            Files.move(staged.toPath(), file.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
        } catch (_: Exception) {
            if (!staged.renameTo(file)) {
                staged.delete()
                error("The outbox record could not be saved")
            }
        }
    }

    override suspend fun delete(hostPin: String, phonePin: String) {
        if (!folder.exists()) folder.mkdirs()
        val base = baseNameFor(hostPin, phonePin)
        val file = File(folder, "$base.sealed")
        val staged = File(folder, "$base.sealed.new")
        val purging = File(folder, "$base.purging")

        // Record revocation/purge before deleting data so an interrupted wipe completes on next read.
        purging.writeText("1")
        file.delete()
        staged.delete()
        purging.delete()
    }

    companion object {
        const val KEY_ALIAS = "orbist-phone-outbox"
        private const val CIPHER = "AES/GCM/NoPadding"
        private const val NONCE_BYTES = 12
        private const val TAG_BITS = 128

        fun baseNameFor(hostPin: String, phonePin: String): String {
            val digest = MessageDigest.getInstance("SHA-256")
                .digest("$hostPin\u0000$phonePin".encodeToByteArray())
            val hex = digest.joinToString("") { "%02x".format(it) }
            return "outbox-$hex"
        }

        fun fileNameFor(hostPin: String, phonePin: String): String = "${baseNameFor(hostPin, phonePin)}.sealed"

        private fun aadFor(hostPin: String, phonePin: String): ByteArray =
            "orbist-outbox-v1\u0000$hostPin\u0000$phonePin".encodeToByteArray()
    }
}
