package dev.cedar.cedar.storage

import android.content.Context
import android.content.ContextWrapper
import android.content.SharedPreferences
import android.os.Build
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import androidx.biometric.BiometricManager
import androidx.biometric.BiometricManager.Authenticators.BIOMETRIC_STRONG
import androidx.biometric.BiometricPrompt
import androidx.core.content.ContextCompat
import androidx.fragment.app.FragmentActivity
import kotlinx.coroutines.suspendCancellableCoroutine
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec
import kotlin.coroutines.resume

/**
 * This phone's way to unlock a locked Cedar without its password: the server enrolled it as a
 * device (`POST /api/vault/devices`) and gave it a secret, which is kept here sealed with an
 * Android Keystore key that only opens after a strong biometric check (a fingerprint or a face
 * the phone counts as secure). The key is lost when someone adds a fingerprint or a face, and
 * the password is needed once more. One enrollment, for the server it was made on.
 */
class DeviceUnlock(context: Context) {
    private val app = context.applicationContext
    private val prefs: SharedPreferences = app.getSharedPreferences("cedar-unlock", Context.MODE_PRIVATE)

    /** What is kept: the server, the device id, and the secret sealed (base64 of IV + ciphertext). */
    data class Enrollment(val server: String, val deviceId: String, val sealed: String)

    /** Whether this phone has a strong biometric set up to unlock with. */
    fun available(): Boolean =
        BiometricManager.from(app).canAuthenticate(BIOMETRIC_STRONG) == BiometricManager.BIOMETRIC_SUCCESS

    /** The enrollment for `server`, if this phone has one. */
    fun enrollment(server: String): Enrollment? {
        val saved = prefs.getString(SERVER, null) ?: return null
        if (saved != server) return null
        val id = prefs.getString(DEVICE_ID, null) ?: return null
        val sealed = prefs.getString(SECRET, null) ?: return null
        return Enrollment(saved, id, sealed)
    }

    /** Forgets the enrollment and its key. */
    fun forget() {
        prefs.edit().clear().apply()
        runCatching { keyStore().deleteEntry(ALIAS) }
    }

    /** A cipher to seal a new secret with, once a biometric check has unlocked it. */
    fun sealingCipher(): Cipher {
        // A fresh key for each enrollment, so an old one can't open the new secret.
        runCatching { keyStore().deleteEntry(ALIAS) }
        return Cipher.getInstance(TRANSFORMATION).apply { init(Cipher.ENCRYPT_MODE, newKey()) }
    }

    /**
     * A cipher to open `enrollment`'s secret with, once a biometric check has unlocked it; `null`
     * when the key is gone (a fingerprint or face was added, or the lock screen removed), which
     * forgets the enrollment.
     */
    fun openingCipher(enrollment: Enrollment): Cipher? = try {
        val sealed = Base64.decode(enrollment.sealed, Base64.NO_WRAP)
        val key = (keyStore().getEntry(ALIAS, null) as? KeyStore.SecretKeyEntry)?.secretKey ?: throw KeyPermanentlyInvalidatedException()
        Cipher.getInstance(TRANSFORMATION).apply { init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(128, sealed, 0, IV_BYTES)) }
    } catch (_: KeyPermanentlyInvalidatedException) {
        forget()
        null
    }

    /** Keeps `secret`, sealed with `cipher` (from [sealingCipher], after the check). */
    fun save(server: String, deviceId: String, secret: String, cipher: Cipher) {
        val sealed = cipher.iv + cipher.doFinal(secret.toByteArray(Charsets.UTF_8))
        prefs.edit()
            .putString(SERVER, server)
            .putString(DEVICE_ID, deviceId)
            .putString(SECRET, Base64.encodeToString(sealed, Base64.NO_WRAP))
            .apply()
    }

    /** The secret, opened with `cipher` (from [openingCipher], after the check). */
    fun open(enrollment: Enrollment, cipher: Cipher): String {
        val sealed = Base64.decode(enrollment.sealed, Base64.NO_WRAP)
        return String(cipher.doFinal(sealed, IV_BYTES, sealed.size - IV_BYTES), Charsets.UTF_8)
    }

    private fun keyStore(): KeyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun newKey(): SecretKey {
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            // Every use needs a strong biometric check, and a new fingerprint or face ends the key.
            .setUserAuthenticationRequired(true)
            .setInvalidatedByBiometricEnrollment(true)
            .apply {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                    setUserAuthenticationParameters(0, KeyProperties.AUTH_BIOMETRIC_STRONG)
                }
            }
            .build()
        generator.init(spec)
        return generator.generateKey()
    }

    private companion object {
        const val ALIAS = "cedar-device-unlock"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val IV_BYTES = 12
        const val SERVER = "server"
        const val DEVICE_ID = "deviceId"
        const val SECRET = "secret"
    }
}

/** How a biometric check ended. */
sealed interface BiometricResult {
    /** Passed: the cipher is unlocked for one use. */
    data class Passed(val cipher: Cipher) : BiometricResult

    /** The person chose the password instead, or backed out. */
    data object Cancelled : BiometricResult

    /** It failed for good (too many tries, no biometric any more); `message` is the system's. */
    data class Failed(val message: String) : BiometricResult
}

/**
 * Asks for a fingerprint or a face (strong biometrics only, as the key requires) to unlock
 * `cipher`. `cancel` is the label of the way out, e.g. "Use password".
 */
suspend fun FragmentActivity.biometricCheck(title: String, subtitle: String, cancel: String, cipher: Cipher): BiometricResult =
    suspendCancellableCoroutine { cont ->
        val prompt = BiometricPrompt(this, ContextCompat.getMainExecutor(this), object : BiometricPrompt.AuthenticationCallback() {
            override fun onAuthenticationSucceeded(result: BiometricPrompt.AuthenticationResult) {
                val unlocked = result.cryptoObject?.cipher
                if (cont.isActive) cont.resume(if (unlocked != null) BiometricResult.Passed(unlocked) else BiometricResult.Failed(""))
            }

            override fun onAuthenticationError(errorCode: Int, errString: CharSequence) {
                if (!cont.isActive) return
                val cancelled = errorCode == BiometricPrompt.ERROR_NEGATIVE_BUTTON ||
                    errorCode == BiometricPrompt.ERROR_USER_CANCELED ||
                    errorCode == BiometricPrompt.ERROR_CANCELED
                cont.resume(if (cancelled) BiometricResult.Cancelled else BiometricResult.Failed(errString.toString()))
            }
        })
        val info = BiometricPrompt.PromptInfo.Builder()
            .setTitle(title)
            .setSubtitle(subtitle)
            .setNegativeButtonText(cancel)
            .setAllowedAuthenticators(BIOMETRIC_STRONG)
            .setConfirmationRequired(false)
            .build()
        prompt.authenticate(info, BiometricPrompt.CryptoObject(cipher))
        cont.invokeOnCancellation { prompt.cancelAuthentication() }
    }

/** The activity behind a Compose context, which may be wrapped (the app's language does). */
fun Context.findActivity(): FragmentActivity? {
    var context: Context? = this
    while (context != null) {
        if (context is FragmentActivity) return context
        context = (context as? ContextWrapper)?.baseContext
    }
    return null
}
