package app.onyxtransfer.mobile

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Encrypts the private key of this phone with a key that never leaves the Android Keystore.
 * Android cannot do the TLS handshakes of the engine itself, so the engine still needs the
 * private key in its memory while the app runs.
 */
object KeyVault {
  private const val PROVIDER = "AndroidKeyStore"
  private const val ALIAS = "onyx-device-identity"
  private const val TRANSFORMATION = "AES/GCM/NoPadding"
  private const val IV_SIZE = 12
  private const val TAG_BITS = 128

  private fun existingKey(): SecretKey? {
    val store = KeyStore.getInstance(PROVIDER).apply { load(null) }
    return store.getKey(ALIAS, null) as SecretKey?
  }

  private fun createKey(): SecretKey {
    val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, PROVIDER)
    val purposes = KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT
    generator.init(
      KeyGenParameterSpec.Builder(ALIAS, purposes)
        .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
        .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
        .setKeySize(256)
        .build()
    )
    return generator.generateKey()
  }

  fun seal(secret: ByteArray): ByteArray {
    val cipher = Cipher.getInstance(TRANSFORMATION)
    cipher.init(Cipher.ENCRYPT_MODE, existingKey() ?: createKey())
    check(cipher.iv.size == IV_SIZE)
    return cipher.iv + cipher.doFinal(secret)
  }

  fun unseal(sealed: ByteArray): ByteArray {
    val key = existingKey()
      ?: throw UserException("Android has lost the key of this phone. Clear the data of the app, then pair your devices again.")
    val cipher = Cipher.getInstance(TRANSFORMATION)
    cipher.init(Cipher.DECRYPT_MODE, key, GCMParameterSpec(TAG_BITS, sealed, 0, IV_SIZE))
    return cipher.doFinal(sealed, IV_SIZE, sealed.size - IV_SIZE)
  }
}
