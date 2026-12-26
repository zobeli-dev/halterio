package dev.halterio.android.account

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import dev.halterio.android.link.Wire
import dev.halterio.android.link.ffi.AccountListener
import dev.halterio.android.link.ffi.AccountTokens
import dev.halterio.android.link.obj
import dev.halterio.android.link.parseJson
import dev.halterio.android.link.str
import dev.halterio.android.model.AccountInfo
import kotlinx.serialization.json.JsonObject
import java.io.File
import java.security.KeyStore
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The signed-in Halterio account as the phone keeps it: who, which workspace,
 * and the token pair. One file, this device only, never backed up, like the
 * Direct Link key (`LinkIdentity`).
 */
data class StoredAccount(val info: AccountInfo, val accessToken: String, val refreshToken: String) {
    fun encode(): String = Wire.json(
        "info" to mapOf(
            "userId" to info.userId, "email" to info.email, "name" to info.name,
            "workspaceId" to info.workspaceId, "workspaceName" to info.workspaceName,
        ),
        "accessToken" to accessToken,
        "refreshToken" to refreshToken,
    )

    companion object {
        fun decode(json: String): StoredAccount? {
            val o = runCatching { parseJson(json) }.getOrNull() as? JsonObject ?: return null
            val info = o.obj("info") ?: return null
            return StoredAccount(
                AccountInfo(
                    userId = info.str("userId") ?: return null,
                    email = info.str("email", ""),
                    name = info.str("name"),
                    workspaceId = info.str("workspaceId") ?: return null,
                    workspaceName = info.str("workspaceName", ""),
                ),
                accessToken = o.str("accessToken") ?: return null,
                refreshToken = o.str("refreshToken") ?: return null,
            )
        }
    }
}

/** How the stored account is encrypted at rest. */
interface Sealer {
    fun seal(plain: ByteArray): ByteArray

    /** null when the bytes aren't this sealer's (a restored file, a lost key). */
    fun open(sealed: ByteArray): ByteArray?
}

/** AES-GCM with a key that never leaves the Android Keystore. */
class KeystoreSealer(private val alias: String = "dev.halterio.account") : Sealer {
    private fun key(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(alias, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(
            KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return generator.generateKey()
    }

    override fun seal(plain: ByteArray): ByteArray {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, key())
        return cipher.iv + cipher.doFinal(plain)
    }

    override fun open(sealed: ByteArray): ByteArray? = runCatching {
        if (sealed.size < 13) return null
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, key(), GCMParameterSpec(128, sealed.copyOfRange(0, 12)))
        cipher.doFinal(sealed.copyOfRange(12, sealed.size))
    }.getOrNull()
}

/**
 * Where the account is kept: `directory` is `noBackupFilesDir`, so the file
 * never leaves this phone. Calls are safe from any thread: the token listener
 * writes from a link thread, before the new pair is used (WorkOS refresh
 * tokens are single use).
 */
class AccountStore(private val directory: File, private val sealer: Sealer = KeystoreSealer()) {
    private val file get() = File(directory, "account.bin")

    @Synchronized
    fun load(): StoredAccount? = read()

    @Synchronized
    fun save(stored: StoredAccount) = write(stored)

    /** The pair rotated: keep the new one with the account it belongs to. */
    @Synchronized
    fun update(accessToken: String, refreshToken: String) {
        val stored = read() ?: return
        write(stored.copy(accessToken = accessToken, refreshToken = refreshToken))
    }

    @Synchronized
    fun clear() {
        file.delete()
    }

    private fun read(): StoredAccount? {
        if (!file.exists()) return null
        val plain = runCatching { sealer.open(file.readBytes()) }.getOrNull() ?: return null
        return StoredAccount.decode(plain.toString(Charsets.UTF_8))
    }

    private fun write(stored: StoredAccount) {
        runCatching {
            directory.mkdirs()
            val temp = File(directory, "account.bin.tmp")
            temp.writeBytes(sealer.seal(stored.encode().toByteArray(Charsets.UTF_8)))
            if (!temp.renameTo(file)) {
                // Some filesystems don't rename over a file.
                file.delete()
                temp.renameTo(file)
            }
        }
    }
}

/**
 * Keeps rotated tokens and tells the app when the sign-in ended. Called on a
 * link thread ([AccountListener]): the write is done before this returns.
 */
class AccountTokenKeeper(private val store: AccountStore, private val ended: () -> Unit) : AccountListener {
    override fun onTokens(tokens: AccountTokens) {
        store.update(tokens.accessToken, tokens.refreshToken)
    }

    // `ended`, not `onSignedOut`: inside this class that name is the listener
    // method itself.
    override fun onSignedOut() {
        ended()
    }
}

/** Which edge this run talks to, and as whom when it is the test rig. */
data class HalterioEdge(val url: String, val devAccount: DevAccount? = null) {
    /** An account on a local edge in dev auth (`user@org`), for the test rig (`scripts/web/dev-rig.sh`). */
    data class DevAccount(val user: String, val org: String)

    companion object {
        /** Halterio's edge (`apps/halterio/src/lib.rs`, `DEFAULT_EDGE_URL`). */
        const val PRODUCTION = "https://api.halterio.com"

        /**
         * The edge for this run. Only a debug build takes the overrides
         * (`edgeURL`, and `devAccount` as `user@org`): they come from intent
         * extras, which any app on the phone can send, so a release build
         * only ever signs in to Halterio's own edge.
         */
        fun resolve(edgeUrl: String?, devAccount: String?, debug: Boolean): HalterioEdge {
            if (!debug) return HalterioEdge(PRODUCTION)
            val dev = devAccount?.let { bearer ->
                val at = bearer.indexOf('@')
                if (at <= 0 || at == bearer.length - 1) null else DevAccount(bearer.substring(0, at), bearer.substring(at + 1))
            }
            return HalterioEdge(edgeUrl?.takeIf { it.isNotEmpty() } ?: PRODUCTION, dev)
        }
    }
}
