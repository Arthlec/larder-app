package com.larder.reminders

import android.app.Activity
import android.content.Context
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.util.Base64
import android.util.Log
import java.security.KeyStore
import java.security.SecureRandom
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
 */
class LarderKeys(activity: Activity) {
    private val context = activity.applicationContext

    /** The database key as 64 hex characters, or "" if the Keystore failed. */
    fun databaseKey(): String =
        try {
            load() ?: create()
        } catch (e: Exception) {
            Log.e(TAG, "cannot provide the database key", e)
            ""
        }

    private fun prefs() = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)

    /** The stored key, or null if there is none or it cannot be unwrapped. */
    private fun load(): String? {
        val iv = prefs().getString(KEY_IV, null) ?: return null
        val wrapped = prefs().getString(KEY_WRAPPED, null) ?: return null
        return try {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(
                Cipher.DECRYPT_MODE,
                keystoreKey() ?: return null,
                GCMParameterSpec(128, Base64.decode(iv, Base64.NO_WRAP)),
            )
            hex(cipher.doFinal(Base64.decode(wrapped, Base64.NO_WRAP)))
        } catch (e: Exception) {
            // Restored from another device, or the Keystore was reset. A new
            // key is made; Rust then sets the unreadable database aside.
            Log.w(TAG, "stored database key unusable, making a new one", e)
            null
        }
    }

    private fun create(): String {
        val keystore = KeyStore.getInstance(ANDROID_KEYSTORE).apply { load(null) }
        keystore.deleteEntry(ALIAS)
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
        prefs().edit()
            .putString(KEY_IV, Base64.encodeToString(cipher.iv, Base64.NO_WRAP))
            .putString(KEY_WRAPPED, Base64.encodeToString(wrapped, Base64.NO_WRAP))
            .commit()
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
    }
}
