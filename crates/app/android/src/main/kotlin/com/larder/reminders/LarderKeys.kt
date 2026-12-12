package com.larder.reminders

import android.app.Activity
import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyPermanentlyInvalidatedException
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import androidx.annotation.Keep
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.AEADBadTagException
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Called from Rust (`crates/app/src/android.rs`): the key the app's database
 * is encrypted with.
 *
 * The 32-byte database key is random. It is stored encrypted (AES-256-GCM)
 * with a key that lives in the Android Keystore, which never lets it leave
 * the device (in secure hardware where the phone has it). A copy of the app's
 * files, from a backup or another phone, is therefore unreadable.
 *
 * `@Keep`: only Rust uses this class, through JNI, so without it the release
 * build's code shrinker (R8) removes it and the app cannot start.
 */
@Keep
class LarderKeys(activity: Activity) {
    private val context = activity.applicationContext

    /**
     * The database key as 64 hex characters, or "" if the Keystore failed.
     *
     * A failure changes nothing: the stored key is replaced only when it is
     * certain that it can never be read again (see [load]). Replacing it on
     * any error would make the database unreadable for good after a Keystore
     * that was merely not ready.
     */
    fun databaseKey(): String =
        try {
            load() ?: create()
        } catch (e: Exception) {
            Log.e(TAG, "cannot provide the database key", e)
            ""
        }

    private fun prefs() = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    /**
     * The stored key, or null when there is none or it is lost for good: the
     * app's files were restored on another device, or the Keystore was reset.
     * A new key is then made and Rust sets the unreadable database aside.
     *
     * Any other failure is thrown, so nothing is replaced.
     */
    private fun load(): String? {
        val iv = prefs().getString(KEY_IV, null) ?: return null
        val wrapped = prefs().getString(KEY_WRAPPED, null) ?: return null
        val wrappingKey = keystoreKey()
        if (wrappingKey == null) {
            Log.w(TAG, "the Keystore no longer holds the wrapping key, making a new database key")
            return null
        }
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(
                Cipher.DECRYPT_MODE,
                wrappingKey,
                GCMParameterSpec(128, Base64.decode(iv, Base64.NO_WRAP)),
            )
            hex(cipher.doFinal(Base64.decode(wrapped, Base64.NO_WRAP)))
        } catch (e: AEADBadTagException) {
            Log.w(TAG, "the stored database key belongs to another wrapping key, making a new one", e)
            null
        } catch (e: KeyPermanentlyInvalidatedException) {
            Log.w(TAG, "the wrapping key was invalidated, making a new database key", e)
            null
        }
    }

    private fun create(): String {
        // Generating under the same alias replaces the Keystore entry.
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, ANDROID_KEYSTORE)
        generator.init(
            KeyGenParameterSpec.Builder(
                ALIAS,
                KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
            )
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        val wrappingKey = generator.generateKey()

        val databaseKey = ByteArray(32).also { SecureRandom().nextBytes(it) }
        val cipher = Cipher.getInstance(TRANSFORMATION)
        cipher.init(Cipher.ENCRYPT_MODE, wrappingKey)
        val wrapped = cipher.doFinal(databaseKey)
        // commit(), not apply(): the key must be on disk before the database
        // is encrypted with it.
        val saved = prefs().edit()
            // What was stored before is kept, for a recovery by hand.
            .putString(KEY_IV_PREVIOUS, prefs().getString(KEY_IV, null))
            .putString(KEY_WRAPPED_PREVIOUS, prefs().getString(KEY_WRAPPED, null))
            .putString(KEY_IV, Base64.encodeToString(cipher.iv, Base64.NO_WRAP))
            .putString(KEY_WRAPPED, Base64.encodeToString(wrapped, Base64.NO_WRAP))
            .commit()
        // A key that is not on disk must not encrypt anything.
        check(saved) { "the database key could not be saved" }
        return hex(databaseKey)
    }

    private fun keystoreKey(): SecretKey? {
        val keystore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        return keystore.getKey(ALIAS, null) as? SecretKey
    }

    private fun hex(bytes: ByteArray) = bytes.joinToString("") { "%02x".format(it) }

    private companion object {
        const val TAG = "LarderKeys"
        const val ANDROID_KEYSTORE = "AndroidKeyStore"
        const val ALIAS = "larder-db"
        const val TRANSFORMATION = "AES/GCM/NoPadding"
        const val PREFS = "larder_keys"
        const val KEY_IV = "db_key_iv"
        const val KEY_WRAPPED = "db_key_wrapped"
        const val KEY_IV_PREVIOUS = "db_key_iv_previous"
        const val KEY_WRAPPED_PREVIOUS = "db_key_wrapped_previous"
    }
}
