package dev.halterio.android.model

import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive

// The composer's attachment and slash-command rules, ported from the web app
// (apps/web/src/lib/model/view.ts, apps/web/src/ui/composer/logic.ts) and the
// desktop (crates/ui/src/attachments.rs). ComposerLogicTests pins each rule.

/** A file attached to the draft, read into memory when it was picked. */
data class DraftAttachment(
    val id: String,
    /** The name it is uploaded under. */
    val name: String,
    val mimeType: String,
    val bytes: ByteArray,
) {
    val isImage: Boolean get() = mimeType.startsWith("image/") || Attachments.isImagePath(name)
    val size: Int get() = bytes.size

    override fun equals(other: Any?): Boolean = other is DraftAttachment && other.id == id
    override fun hashCode(): Int = id.hashCode()
}

object Attachments {
    /**
     * The trailer's header for every attached file, images or not: the engine, the desktop
     * (attachments.rs) and the web app all look for exactly this line.
     */
    const val HEADER = "Attached images (local files — open them to view):"

    /** The engine's cap on one uploaded file (uploads.rs `MAX_BYTES`). */
    const val MAX_BYTES: Long = 32L * 1024 * 1024

    /** The most files one message carries (the web's `MAX_ATTACHMENTS`). */
    const val MAX_COUNT = 12

    /** 680 000 base64 characters per `UploadChunk`: under the relay's 1 MiB message limit, and a multiple of 3 bytes. */
    const val CHUNK_BYTES = 510_000

    /** Chunks in flight at once, and tries per chunk. */
    const val WINDOW = 3
    const val TRIES = 3

    private val IMAGE_NAME = Regex("""\.(png|jpe?g|gif|webp|bmp|heic|tiff?)$""", RegexOption.IGNORE_CASE)

    /** A path or file name the transcript draws as a picture; anything else is a file chip. */
    fun isImagePath(path: String): Boolean = IMAGE_NAME.containsMatchIn(path)

    /**
     * Whether `size` bytes pass the engine's check. It measures the staged base64, which
     * rounds up to whole 3-byte groups, so a file within two bytes of 32 MiB is refused.
     */
    fun fits(size: Long): Boolean = (size + 2) / 3 * 3 <= MAX_BYTES

    /** Why a file can't be attached, as a sentence; null when it can. */
    fun problem(name: String?, size: Long): String? {
        val shown = name?.takeIf { it.isNotEmpty() } ?: "that file"
        if (!fits(size)) return "Couldn’t attach $shown because it’s larger than 32 MB."
        if (size == 0L) return "Couldn’t attach $shown because it’s empty."
        return null
    }

    /** Image types agents read as they are; anything else from Photos becomes a JPEG. */
    fun keepsImageType(mimeType: String): Boolean =
        mimeType.lowercase() in setOf("image/png", "image/jpeg", "image/jpg", "image/gif", "image/webp")

    /** Whether a picked image has to be re-encoded (HEIC/HEIF and other types agents can't read). */
    fun needsJpeg(mimeType: String, name: String?): Boolean {
        val type = mimeType.lowercase()
        if (type.startsWith("image/")) return !keepsImageType(type)
        return name != null && Regex("""\.(heic|heif)$""", RegexOption.IGNORE_CASE).containsMatchIn(name)
    }

    private val EXTENSIONS = mapOf(
        "image/png" to "png", "image/jpeg" to "jpg", "image/jpg" to "jpg", "image/gif" to "gif", "image/webp" to "webp",
        "text/plain" to "txt", "text/markdown" to "md", "text/csv" to "csv", "text/html" to "html",
        "application/json" to "json", "application/pdf" to "pdf", "application/zip" to "zip",
    )

    /**
     * The name a file is uploaded under. A file keeps its own name (an image's extension
     * follows its type when it was converted); a nameless image becomes `image-1.jpg`, a
     * nameless file `file-1` with its type's extension. `index` counts from 0.
     */
    fun name(sourceName: String?, mimeType: String, index: Int): String {
        val type = mimeType.lowercase().substringBefore(';').trim()
        val ext = EXTENSIONS[type]
        val given = sourceName?.trim()?.takeIf { it.isNotEmpty() }
        if (type.startsWith("image/")) {
            val wanted = ext ?: "jpg"
            if (given == null) return "image-${index + 1}.$wanted"
            val stem = given.substringBeforeLast('.', given)
            val current = given.substringAfterLast('.', "").lowercase()
            val same = current == wanted || (wanted == "jpg" && current == "jpeg")
            return if (same) given else "$stem.$wanted"
        }
        if (given != null) return given
        return "file-${index + 1}" + (ext?.let { ".$it" } ?: "")
    }

    /** "2.4 MB", "830 KB", "12 bytes". */
    fun sizeLabel(bytes: Long): String = when {
        bytes >= 1024 * 1024 -> String.format(java.util.Locale.US, "%.1f MB", bytes / (1024.0 * 1024.0))
        bytes >= 1024 -> "${(bytes + 512) / 1024} KB"
        bytes == 1L -> "1 byte"
        else -> "$bytes bytes"
    }

    /** attachments.rs: the prompt text that carries attachment paths as a trailer. */
    fun withAttachments(text: String, paths: List<String>): String {
        if (paths.isEmpty()) return text
        val body = if (text.isNotBlank()) text else placeholder(paths)
        return "$body\n\n$HEADER\n" + paths.joinToString("\n") { "- $it" }
    }

    /** The text of a message that is only attachments. */
    fun placeholder(paths: List<String>): String =
        if (paths.all(::isImagePath)) "See the attached image(s)." else "See the attached file(s)."

    /** A user message's text without its trailer, and the trailer's paths. */
    data class Split(val text: String, val paths: List<String>)

    fun split(text: String): Split {
        val marker = "\n\n$HEADER\n"
        val at = text.lastIndexOf(marker)
        if (at < 0) return Split(text, emptyList())
        val lines = text.substring(at + marker.length).split("\n")
        if (lines.isEmpty() || !lines.all { it.startsWith("- ") }) return Split(text, emptyList())
        return Split(text.substring(0, at), lines.map { it.substring(2) })
    }

    /** The `[start, end)` byte ranges of a file's chunks; one empty chunk for an empty file. */
    fun chunks(size: Int, chunk: Int = CHUNK_BYTES): List<IntRange> {
        if (size == 0) return listOf(0 until 0)
        return (0 until size step chunk).map { it until minOf(size, it + chunk) }
    }

    /** The file name a host path ends in. */
    fun fileName(path: String): String = path.substringAfterLast('/').substringAfterLast('\\')

    /** What a chip says for a path: an engine upload (`…/uploads/<id8>-name`) without its id (the web's `attachmentLabel`). */
    fun label(path: String): String {
        val base = fileName(path)
        return if (Regex("""[\\/]uploads[\\/][^\\/]+$""").containsMatchIn(path)) base.replace(Regex("^[0-9A-Za-z]{8}-(?=.)"), "") else base
    }
}

/** One row of the "/" list. */
data class SlashRow(
    val name: String,
    val description: String,
    val inputHint: String?,
    /** Set for a skill's slash invocation. */
    val isSkill: Boolean = false,
) {
    val label: String get() = "/$name"
}

object SlashCommands {
    private val NAME_CHAR = Regex("""[\p{L}\p{N}\-_:.]""")

    /**
     * The typed `/token` when the draft starts with `/` and its first token has no space
     * yet: the query after the slash. null otherwise (a path like `/usr/bin` included).
     */
    fun query(draft: String): String? {
        if (!draft.startsWith("/")) return null
        val query = draft.substring(1)
        if (query.any { it.isWhitespace() }) return null
        if (!query.all { NAME_CHAR.matches(it.toString()) }) return null
        return query
    }

    /** `ListCommands`, then skills with a slash `command` from `ListSkills`, each name once. */
    fun rows(commands: List<SlashRow>, skills: List<SlashRow>): List<SlashRow> {
        val seen = mutableSetOf<String>()
        return (commands + skills).filter { seen.add(it.name) }
    }

    /** The list for the typed query. */
    fun filter(rows: List<SlashRow>, query: String): List<SlashRow> =
        ModelPicker.filterRank(query, rows) { "${it.name} ${it.description}" }.let { ranked ->
            // The name is what's typed: a name match first, descriptions only after.
            if (query.isEmpty()) ranked else ranked.filter { query.lowercase() in it.name.lowercase() } + ranked.filter { query.lowercase() !in it.name.lowercase() }
        }

    /** The draft after tapping a row: the token becomes `/name `, the rest kept. */
    fun apply(draft: String, row: SlashRow): String {
        val end = draft.indexOfFirst { it.isWhitespace() }.let { if (it < 0) draft.length else it }
        val rest = draft.substring(end).trimStart()
        return "/${row.name} $rest"
    }

    /** `ListCommands` rows (`SlashCommand {name, description, inputHint?}`). */
    fun decodeCommands(reply: kotlinx.serialization.json.JsonElement?): List<SlashRow> =
        (reply as? JsonArray).orEmpty().mapNotNull { element ->
            val o = element as? JsonObject ?: return@mapNotNull null
            val name = o.string("name")?.removePrefix("/")?.takeIf { it.isNotEmpty() && it.none(Char::isWhitespace) } ?: return@mapNotNull null
            SlashRow(name, o.string("description").orEmpty(), o.string("inputHint")?.takeIf { it.isNotEmpty() })
        }

    /** `ListSkills` rows that have a slash invocation (`command: {name, harness}`), enabled ones only. */
    fun decodeSkills(reply: kotlinx.serialization.json.JsonElement?): List<SlashRow> =
        (reply as? JsonArray).orEmpty().mapNotNull { element ->
            val o = element as? JsonObject ?: return@mapNotNull null
            if ((o["enabled"] as? JsonPrimitive)?.content == "false") return@mapNotNull null
            val command = (o["command"] as? JsonObject)?.string("name")?.removePrefix("/")
                ?.takeIf { it.isNotEmpty() && it.none(Char::isWhitespace) } ?: return@mapNotNull null
            SlashRow(command, o.string("description").orEmpty(), null, isSkill = true)
        }

    private fun JsonObject.string(key: String): String? = (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content
}
