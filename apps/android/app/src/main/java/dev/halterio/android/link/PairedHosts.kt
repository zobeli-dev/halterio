package dev.halterio.android.link

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import java.io.File
import java.security.KeyStore
import java.security.SecureRandom
import java.time.Instant
import java.util.Base64
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * This phone's Direct Link identity: a 32-byte X25519 private key (any 32
 * bytes clamp into a valid key), wrapped with an AES key that never leaves the
 * Android Keystore. The wrapped key lives in `noBackupFilesDir`, so it is
 * never backed up or moved to another phone (mobile-app.md §6.3). Next to it,
 * wrapped the same way, the 32-byte seed of its Ed25519 signing key, which
 * proves its keys to the account device directory (one-connection-model.md §3).
 */
class LinkIdentity(private val directory: File) {
    private val file get() = File(directory, "link-identity.bin")
    private val signingFile get() = File(directory, "link-signing.bin")
    private var cached: ByteArray? = null
    private var cachedSigning: ByteArray? = null

    @Synchronized
    fun privateKey(): ByteArray {
        cached?.let { return it }
        return key(file).also { cached = it }
    }

    @Synchronized
    fun signingSeed(): ByteArray {
        cachedSigning?.let { return it }
        return key(signingFile).also { cachedSigning = it }
    }

    private fun key(file: File): ByteArray {
        load(file)?.let { return it }
        val bytes = ByteArray(32).also { SecureRandom().nextBytes(it) }
        store(file, bytes)
        return bytes
    }

    /**
     * A new key orphans every pairing; only for "Forget all computers". The
     * signing key goes too: the account directory pins the pair.
     */
    @Synchronized
    fun reset() {
        cached = null
        cachedSigning = null
        file.delete()
        signingFile.delete()
        runCatching { keyStore().deleteEntry(ALIAS) }
    }

    private fun keyStore(): KeyStore = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }

    private fun wrappingKey(): SecretKey {
        (keyStore().getKey(ALIAS, null) as? SecretKey)?.let { return it }
        val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore")
        generator.init(
            KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                .setKeySize(256)
                .build(),
        )
        return generator.generateKey()
    }

    private fun load(file: File): ByteArray? {
        if (!file.exists()) return null
        val data = file.readBytes()
        if (data.size < 13) return null
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.DECRYPT_MODE, wrappingKey(), GCMParameterSpec(128, data.copyOfRange(0, 12)))
        val key = cipher.doFinal(data.copyOfRange(12, data.size))
        check(key.size == 32) { "The stored Direct Link key is damaged." }
        return key
    }

    private fun store(file: File, key: ByteArray) {
        val cipher = Cipher.getInstance("AES/GCM/NoPadding")
        cipher.init(Cipher.ENCRYPT_MODE, wrappingKey())
        directory.mkdirs()
        val temp = File(directory, "${file.name}.tmp")
        temp.writeBytes(cipher.iv + cipher.doFinal(key))
        temp.renameTo(file)
    }

    private companion object {
        const val ALIAS = "dev.halterio.link.identity"
    }
}

/**
 * A computer this phone paired with: everything needed to resume. Host keys
 * and addresses aren't secret; they live in the app's files.
 */
data class PairedHost(
    val id: String,
    val name: String,
    val hostKey: ByteArray,
    val fingerprint: String,
    /** Candidates, most recently successful first. */
    val addresses: List<String>,
    val scopes: List<String>,
    val pairedAt: Instant,
    /** Set when this is one of the account's Cloud computers, paired with through the edge (MC2): its id there (`cc-…`). */
    val cloudComputerId: String? = null,
) {
    fun promoted(address: String) = copy(addresses = listOf(address) + addresses.filter { it != address })

    fun encode(): Map<String, Any?> = mapOf(
        "id" to id, "name" to name, "hostKey" to Base64.getEncoder().encodeToString(hostKey),
        "fingerprint" to fingerprint, "addresses" to addresses, "scopes" to scopes, "pairedAt" to pairedAt.toString(),
        "cloudComputerId" to cloudComputerId,
    )

    override fun equals(other: Any?): Boolean =
        other is PairedHost && id == other.id && name == other.name && hostKey.contentEquals(other.hostKey) &&
            fingerprint == other.fingerprint && addresses == other.addresses && scopes == other.scopes && pairedAt == other.pairedAt &&
            cloudComputerId == other.cloudComputerId

    override fun hashCode(): Int = id.hashCode()

    companion object {
        fun decode(o: JsonObject): PairedHost? {
            val id = o.str("id") ?: return null
            val key = o.str("hostKey")?.let { runCatching { Base64.getDecoder().decode(it) }.getOrNull() } ?: return null
            return PairedHost(
                id, o.str("name", id), key, o.str("fingerprint", ""), o.strings("addresses"), o.strings("scopes"),
                o.date("pairedAt") ?: Instant.now(), o.str("cloudComputerId"),
            )
        }
    }
}

/** Paired computers, in pairing order. `directory` null keeps them in memory (tests). */
class PairedHostStore(directory: File?) {
    private val file = directory?.let { File(it, "paired-hosts.json") }

    var hosts: List<PairedHost> = file?.takeIf { it.exists() }
        ?.let { runCatching { parseJson(it.readText()).objects.mapNotNull(PairedHost::decode) }.getOrNull() }
        ?: emptyList()
        private set

    private val pinsFile = directory?.let { File(it, "dl-pins.json") }

    /**
     * Computers this phone has seen speak Direct Link through the account
     * relay (WB-1): they are never dialed plaintext again, whatever the edge
     * later says. Only ever added to.
     */
    var dlPins: Set<String> = pinsFile?.takeIf { it.exists() }
        ?.let { file ->
            runCatching {
                (parseJson(file.readText()) as? JsonArray).orEmpty()
                    .mapNotNull { (it as? JsonPrimitive)?.takeIf { p -> p.isString }?.content }.toSet()
            }.getOrNull()
        }
        ?: emptySet()
        private set

    fun addDlPins(ids: Collection<String>) {
        if (dlPins.containsAll(ids)) return
        dlPins = dlPins + ids
        val file = pinsFile ?: return
        file.parentFile?.mkdirs()
        val temp = File(file.parentFile, file.name + ".tmp")
        temp.writeText(Wire.element(dlPins.sorted()).toString())
        temp.renameTo(file)
    }

    private val lockPinFile = directory?.let { File(it, "account-lock-pin.json") }

    /**
     * The account lock as this phone pinned it (F3-4), as mobile-link writes
     * it (`Account.accountLockPin()`). Empty until the first read.
     */
    var lockPin: String = lockPinFile?.takeIf { it.exists() }?.let { runCatching { it.readText() }.getOrNull() } ?: ""
        private set

    fun saveLockPin(pin: String) {
        if (pin == lockPin) return
        lockPin = pin
        val file = lockPinFile ?: return
        file.parentFile?.mkdirs()
        val temp = File(file.parentFile, file.name + ".tmp")
        temp.writeText(pin)
        temp.renameTo(file)
    }

    fun upsert(host: PairedHost) {
        hosts = hosts.filter { it.id != host.id } + host
        save()
    }

    fun remove(id: String) {
        hosts = hosts.filter { it.id != id }
        save()
    }

    fun promote(address: String, id: String) {
        val host = hosts.firstOrNull { it.id == id } ?: return
        if (host.addresses.firstOrNull() == address) return
        hosts = hosts.map { if (it.id == id) it.promoted(address) else it }
        save()
    }

    private fun save() {
        val file = file ?: return
        file.parentFile?.mkdirs()
        val temp = File(file.parentFile, file.name + ".tmp")
        temp.writeText(Wire.element(hosts.map { it.encode() }).toString())
        temp.renameTo(file)
    }
}
