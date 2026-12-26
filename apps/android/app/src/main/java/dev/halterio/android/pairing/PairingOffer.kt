package dev.halterio.android.pairing

import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.charset.CharacterCodingException
import java.nio.charset.CodingErrorAction
import java.time.Instant
import java.util.Base64

/**
 * The `halterio://pair?…` link a host's QR code carries (remote-control.md
 * §4.1), parsed as strictly as `crates/remote/src/offer.rs::Offer::parse`.
 * Read from untrusted input (a scanned image, a pasted link).
 */
data class PairingOffer(
    val deviceId: String,
    val name: String,
    /** The host's static key, pinned for the handshake. */
    val hostKey: ByteArray,
    /** The 32-byte pairing secret. Never logged or shown. */
    val secret: ByteArray,
    val addresses: List<String>,
    val expiresAt: Instant,
) {
    fun isExpired(now: Instant = Instant.now()): Boolean = !now.isBefore(expiresAt)

    override fun equals(other: Any?): Boolean =
        other is PairingOffer && deviceId == other.deviceId && name == other.name && hostKey.contentEquals(other.hostKey) &&
            secret.contentEquals(other.secret) && addresses == other.addresses && expiresAt == other.expiresAt

    override fun hashCode(): Int = deviceId.hashCode() * 31 + expiresAt.hashCode()

    override fun toString(): String = "PairingOffer($name, $addresses)"

    class ParseException(message: String) : Exception(message) {
        companion object {
            val tooLong get() = ParseException("That code is too long to be a Halterio pairing code.")
            fun invalid(why: String) = ParseException("That isn’t a valid Halterio pairing code ($why).")
        }
    }

    /** Where a scanned, pasted or opened link leads (M-02): to a confirmation, never straight to pairing. */
    sealed interface Start {
        /** Show the computer's name and key; pair only when the person says so. */
        data class Confirm(val offer: PairingOffer, val uri: String) : Start
        data class Refused(val message: String) : Start
    }

    companion object {
        const val PREFIX = "halterio://pair?"

        /** A link from the scanner, the clipboard or another app → what the pairing screen shows first. */
        fun start(text: String, now: Instant = Instant.now()): Start {
            val uri = text.trim()
            return try {
                val offer = parse(uri)
                if (offer.isExpired(now)) Start.Refused("That code has expired. Start pairing again on the computer.") else Start.Confirm(offer, uri)
            } catch (error: ParseException) {
                Start.Refused(error.message ?: "That isn’t a valid Halterio pairing code.")
            }
        }
        const val MAX_LENGTH = 2048
        const val MAX_NAME_BYTES = 128
        const val MAX_ADDRESSES = 8
        const val PROTOCOL_VERSION = 1

        private val KEYS = setOf("v", "d", "n", "k", "s", "a", "e")

        /**
         * Unknown parameters are ignored so newer hosts can add some; a missing,
         * repeated or malformed known one is an error.
         */
        fun parse(uri: String): PairingOffer {
            if (uri.toByteArray(Charsets.UTF_8).size > MAX_LENGTH) throw ParseException.tooLong
            if (!uri.startsWith(PREFIX)) throw ParseException.invalid("not a halterio://pair link")
            val fields = mutableMapOf<String, String>()
            for (pair in uri.substring(PREFIX.length).split("&")) {
                val parts = pair.split("=", limit = 2)
                val key = parts[0]
                if (key !in KEYS) continue
                if (key in fields) throw ParseException.invalid("`$key` given twice")
                fields[key] = parts.getOrElse(1) { "" }
            }
            fun field(key: String): String = fields[key] ?: throw ParseException.invalid("missing `$key`")

            val version = field("v").toIntOrNull() ?: throw ParseException.invalid("bad version")
            if (version != PROTOCOL_VERSION) throw ParseException.invalid("unsupported version $version")
            val deviceId = percentDecode(field("d"))
            if (deviceId.isEmpty() || deviceId.toByteArray(Charsets.UTF_8).size > MAX_NAME_BYTES) throw ParseException.invalid("bad device id")
            val name = cleanLabel(percentDecode(field("n")), MAX_NAME_BYTES) ?: throw ParseException.invalid("bad host name")
            val hostKey = key32(field("k")) ?: throw ParseException.invalid("bad host key")
            val secret = key32(field("s")) ?: throw ParseException.invalid("bad secret")
            val addresses = mutableListOf<String>()
            for (raw in field("a").split(",")) {
                if (raw.isEmpty()) continue
                val address = percentDecode(raw)
                if (!validAddress(address)) throw ParseException.invalid("bad address")
                addresses += address
            }
            if (addresses.size > MAX_ADDRESSES) throw ParseException.invalid("too many addresses")
            val expiry = field("e").toULongOrNull() ?: throw ParseException.invalid("bad expiry")
            return PairingOffer(deviceId, name, hostKey, secret, addresses, Instant.ofEpochSecond(expiry.toLong()))
        }

        /** Trimmed, control characters removed, 1…`maxBytes` bytes. */
        fun cleanLabel(text: String, maxBytes: Int): String? {
            val sb = StringBuilder()
            var i = 0
            while (i < text.length) {
                val cp = text.codePointAt(i)
                i += Character.charCount(cp)
                val type = Character.getType(cp)
                if (type == Character.CONTROL.toInt() || type == Character.FORMAT.toInt()) continue
                sb.appendCodePoint(cp)
            }
            val cleaned = sb.toString().trim { it == ' ' || it == '\t' || Character.isSpaceChar(it) }
            return if (cleaned.isNotEmpty() && cleaned.toByteArray(Charsets.UTF_8).size <= maxBytes) cleaned else null
        }

        /** `host:port`, `[v6]:port` or `name:port`, port 1–65535. */
        fun validAddress(address: String): Boolean {
            val colon = address.lastIndexOf(':')
            if (colon < 0) return false
            val host = address.substring(0, colon)
            // Rust's `u16::from_str`: digits with an optional leading `+`.
            val portText = address.substring(colon + 1).removePrefix("+")
            if (portText.isEmpty() || !portText.all { it in '0'..'9' }) return false
            val port = portText.toIntOrNull() ?: return false
            if (port !in 1..65535) return false
            return host.isNotEmpty() && host.length <= 253 &&
                host.all { it.code < 128 && (it.isLetterOrDigit() || it in "-.:[]%_") }
        }

        fun key32(text: String): ByteArray? {
            // URL-safe base64 without padding (`URL_SAFE_NO_PAD`).
            if (!text.all { it.code < 128 && (it.isLetterOrDigit() || it == '-' || it == '_') }) return null
            var base64 = text.replace('-', '+').replace('_', '/')
            base64 += "=".repeat((4 - base64.length % 4) % 4)
            val data = runCatching { Base64.getDecoder().decode(base64) }.getOrNull() ?: return null
            return data.takeIf { it.size == 32 }
        }

        /** `%XX` escapes (exactly two hex digits) and `+` as space; UTF-8 only. */
        fun percentDecode(text: String): String {
            val bytes = text.toByteArray(Charsets.UTF_8)
            val out = ByteArrayOutputStream()
            var i = 0
            while (i < bytes.size) {
                when (bytes[i]) {
                    '%'.code.toByte() -> {
                        // Two hex digits exactly; a sign isn't one (security review R-10).
                        val high = bytes.getOrNull(i + 1)?.let(::hexValue)
                        val low = bytes.getOrNull(i + 2)?.let(::hexValue)
                        if (high == null || low == null) throw ParseException.invalid("bad percent escape")
                        out.write(high shl 4 or low)
                        i += 3
                    }
                    '+'.code.toByte() -> {
                        out.write(' '.code)
                        i += 1
                    }
                    else -> {
                        out.write(bytes[i].toInt())
                        i += 1
                    }
                }
            }
            val decoder = Charsets.UTF_8.newDecoder()
                .onMalformedInput(CodingErrorAction.REPORT)
                .onUnmappableCharacter(CodingErrorAction.REPORT)
            return try {
                decoder.decode(ByteBuffer.wrap(out.toByteArray())).toString()
            } catch (error: CharacterCodingException) {
                throw ParseException.invalid("not UTF-8")
            }
        }

        private fun hexValue(byte: Byte): Int? = when (val c = byte.toInt().toChar()) {
            in '0'..'9' -> c - '0'
            in 'a'..'f' -> c - 'a' + 10
            in 'A'..'F' -> c - 'A' + 10
            else -> null
        }
    }
}

/**
 * The 12-character code typed on devices without a camera: 60 bits as
 * Crockford base32, `XXXX-XXXX-XXXX` (`offer.rs::PairingCode`).
 */
@JvmInline
value class PairingCode(val value: Long) {
    override fun toString(): String {
        val out = StringBuilder()
        for (i in 0 until LENGTH) {
            if (i > 0 && i % 4 == 0) out.append('-')
            val shift = 5 * (LENGTH - 1 - i)
            out.append(ALPHABET[((value ushr shift) and 31).toInt()])
        }
        return out.toString()
    }

    companion object {
        const val ALPHABET = "0123456789ABCDEFGHJKMNPQRSTVWXYZ"
        const val LENGTH = 12

        /** Case-insensitive; hyphens and spaces ignored; `O`→0 and `I`/`L`→1. */
        fun parse(text: String): PairingCode? {
            var value = 0L
            var count = 0
            for (character in text.uppercase()) {
                val digit = when (character) {
                    '-', ' ' -> continue
                    'O' -> 0
                    'I', 'L' -> 1
                    else -> ALPHABET.indexOf(character).takeIf { it >= 0 } ?: return null
                }
                count += 1
                if (count > LENGTH) break
                value = (value shl 5) or digit.toLong()
            }
            return if (count == LENGTH) PairingCode(value) else null
        }

        /** Reformat partial input as the person types: uppercase, grouped by four. */
        fun format(text: String): String {
            val characters = text.uppercase().filter { it != '-' && it != ' ' }.take(LENGTH)
            val out = StringBuilder()
            characters.forEachIndexed { index, c ->
                if (index > 0 && index % 4 == 0) out.append('-')
                out.append(c)
            }
            return out.toString()
        }
    }
}
