package dev.orbist.android.kit

import java.security.GeneralSecurityException
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.spec.GCMParameterSpec
import javax.crypto.spec.SecretKeySpec
import kotlinx.serialization.json.Json

object PushSeal {
    private const val KEY_BYTES = 32
    private const val NONCE_BYTES = 12
    private const val TAG_BITS = 128

    fun open(key: String, sealed: String): Frame? =
        try {
            val secret = Base64.getUrlDecoder().decode(key)
            val bytes = Base64.getUrlDecoder().decode(sealed)
            require(secret.size == KEY_BYTES && bytes.size > NONCE_BYTES)
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(
                Cipher.DECRYPT_MODE,
                SecretKeySpec(secret, "AES"),
                GCMParameterSpec(TAG_BITS, bytes, 0, NONCE_BYTES),
            )
            val text = cipher.doFinal(bytes, NONCE_BYTES, bytes.size - NONCE_BYTES)
            Frame.read(Json.parseToJsonElement(text.decodeToString()))
        } catch (_: GeneralSecurityException) {
            null
        } catch (_: IllegalArgumentException) {
            null
        }
}
