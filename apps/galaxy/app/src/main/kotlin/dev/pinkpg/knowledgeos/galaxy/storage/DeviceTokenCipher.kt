package dev.pinkpg.knowledgeos.galaxy.storage

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.security.KeyStore
import java.security.SecureRandom
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * Galaxy 동기화 기기 토큰(`device_token`)을 저장소 기록 시 암호화·복호화하는 경계입니다.
 * Android 단말에서는 하드웨어/OS 보호 `AndroidKeyStore` AES-256-GCM 키를 사용하고,
 * 비-Android JVM 단위 테스트 환경에서는 프로세스 내 임시 AES-256-GCM 키로 동일 암호문을 검증합니다.
 */
interface DeviceTokenProtector {
    fun protect(plaintext: String): String
    fun unprotect(encoded: String): String?
}

object DeviceTokenCipher {
    const val WIRE_PREFIX = "ks-aesgcm-v1:"
    private const val ANDROID_KEYSTORE = "AndroidKeyStore"
    private const val KEY_ALIAS = "knowledgeos_galaxy_sync_device_token_v1"

    @Volatile
    private var cachedDefault: DeviceTokenProtector? = null

    fun defaultProtector(): DeviceTokenProtector {
        cachedDefault?.let { return it }
        val resolved = runCatching { AndroidKeyStoreTokenProtector(KEY_ALIAS).also { it.ensureKey() } }
            .getOrElse { AesGcmDeviceTokenProtector.ephemeral() }
        cachedDefault = resolved
        return resolved
    }
}

class AesGcmDeviceTokenProtector(
    private val secretKeyProvider: () -> SecretKey,
) : DeviceTokenProtector {
    override fun protect(plaintext: String): String {
        val cipher = Cipher.getInstance(TRANSFORMATION)
        val iv = ByteArray(GCM_IV_BYTES)
        SecureRandom().nextBytes(iv)
        cipher.init(Cipher.ENCRYPT_MODE, secretKeyProvider(), GCMParameterSpec(GCM_TAG_BITS, iv))
        val ciphertext = cipher.doFinal(plaintext.toByteArray(Charsets.UTF_8))
        val encoder = Base64.getEncoder()
        return "${DeviceTokenCipher.WIRE_PREFIX}${encoder.encodeToString(iv)}:${encoder.encodeToString(ciphertext)}"
    }

    override fun unprotect(encoded: String): String? {
        if (!encoded.startsWith(DeviceTokenCipher.WIRE_PREFIX)) return null
        val payload = encoded.removePrefix(DeviceTokenCipher.WIRE_PREFIX)
        val sep = payload.indexOf(':')
        if (sep <= 0 || sep >= payload.lastIndex) return null
        return runCatching {
            val decoder = Base64.getDecoder()
            val iv = decoder.decode(payload.substring(0, sep))
            val ciphertext = decoder.decode(payload.substring(sep + 1))
            if (iv.size != GCM_IV_BYTES || ciphertext.isEmpty()) return null
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, secretKeyProvider(), GCMParameterSpec(GCM_TAG_BITS, iv))
            cipher.doFinal(ciphertext).toString(Charsets.UTF_8)
        }.getOrNull()
    }

    companion object {
        private const val TRANSFORMATION = "AES/GCM/NoPadding"
        private const val GCM_IV_BYTES = 12
        private const val GCM_TAG_BITS = 128

        fun ephemeral(): AesGcmDeviceTokenProtector {
            val generator = KeyGenerator.getInstance("AES")
            generator.init(256)
            val key = generator.generateKey()
            return AesGcmDeviceTokenProtector { key }
        }
    }
}

internal class AndroidKeyStoreTokenProtector(
    private val keyAlias: String,
) : DeviceTokenProtector {
    private val delegate = AesGcmDeviceTokenProtector(::ensureKey)

    fun ensureKey(): SecretKey {
        val keyStore = KeyStore.getInstance("AndroidKeyStore")
        keyStore.load(null)
        val existing = keyStore.getKey(keyAlias, null) as? SecretKey
        if (existing != null) return existing

        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        val spec = KeyGenParameterSpec.Builder(
            keyAlias,
            KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT,
        )
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setRandomizedEncryptionRequired(true)
            .build()
        generator.init(spec)
        return generator.generateKey()
            ?: error("AndroidKeyStore returned null key for alias $keyAlias")
    }

    override fun protect(plaintext: String): String = delegate.protect(plaintext)

    override fun unprotect(encoded: String): String? = delegate.unprotect(encoded)
}
