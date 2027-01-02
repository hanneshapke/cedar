package dev.cedar.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.buildJsonObject
import kotlinx.serialization.json.put
import org.conscrypt.Conscrypt
import org.conscrypt.HpkeContextSender
import java.security.KeyFactory
import java.security.Provider
import java.security.spec.EncodedKeySpec
import java.util.Base64

/** `GET /api/credentials/sealing-key`: the key a value is sealed to before it is sent. */
@Serializable
data class SealingKey(
    val alg: String = "",
    @SerialName("key_id") val keyId: String,
    /** ML-KEM-768's public key and X25519's, one after the other, in base64. */
    @SerialName("public_key") val publicKey: String,
    /** HPKE's `info`. */
    val info: String,
)

/**
 * Sealing a secret to the server's key before it leaves the phone, so that nothing on the way
 * can read it even where TLS ends before Cedar (a proxy, a tunnel): HPKE (RFC 9180, base mode)
 * with the X-Wing KEM (ML-KEM-768 and X25519 together, so it holds against a quantum computer as
 * long as either does), HKDF-SHA256 and AES-256-GCM. The same scheme as cedar-vault's `pq::seal`
 * and the web page's `seal.js`; cedar-vault's `tests/interop.rs` opens what this seals.
 *
 * The Android versions this app runs on can't be relied on to have ML-KEM, so this is Conscrypt's
 * (BoringSSL), which the app carries. It is used for this alone: the app's connections keep the
 * system's TLS.
 */
object Sealing {
    /** The scheme, as the server names it. Another one is for a newer app. */
    const val ALG = "hpke-xwing-hkdfsha256-aes256gcm"
    private const val SUITE = "XWING/HKDF_SHA256/AES_256_GCM"
    private const val PUBLIC_KEY_BYTES = 1184 + 32

    /** Conscrypt, when its native library loads here and has the suite. Never installed globally. */
    private val provider: Provider? by lazy {
        runCatching {
            Conscrypt.newProvider().also { HpkeContextSender.getInstance(SUITE, it) }
        }.getOrNull()
    }

    /** Whether this phone can seal. Loads a native library the first time: not for the main thread. */
    fun available(): Boolean = provider != null

    /** `value` sealed to `key`, as a request carries it in `sealed`. */
    fun seal(key: SealingKey, value: JsonObject): JsonObject {
        val provider = checkNotNull(provider) { "this phone can't seal" }
        require(key.alg == ALG) { "unknown sealing scheme ${key.alg}" }
        val raw = Base64.getDecoder().decode(key.publicKey)
        require(raw.size == PUBLIC_KEY_BYTES) { "unexpected sealing key" }
        val sender = HpkeContextSender.getInstance(SUITE, provider)
        sender.init(KeyFactory.getInstance("XWING", provider).generatePublic(RawKey(raw)), key.info.toByteArray())
        val ciphertext = sender.seal(value.toString().toByteArray(), key.keyId.toByteArray())
        val base64 = Base64.getEncoder()
        return buildJsonObject {
            put("key_id", key.keyId)
            put("enc", base64.encodeToString(sender.encapsulated))
            put("ciphertext", base64.encodeToString(ciphertext))
        }
    }

    private class RawKey(bytes: ByteArray) : EncodedKeySpec(bytes) {
        override fun getFormat() = "raw"
    }
}
