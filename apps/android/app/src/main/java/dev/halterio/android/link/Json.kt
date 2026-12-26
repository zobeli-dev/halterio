package dev.halterio.android.link

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonElement
import kotlinx.serialization.json.JsonNull
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.booleanOrNull
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.intOrNull
import kotlinx.serialization.json.longOrNull
import java.time.Instant
import java.time.OffsetDateTime

// Lenient reads of the engine's camelCase JSON: a missing, null or mistyped
// field reads as absent, like the Rust side's `#[serde(default)]`.

fun parseJson(text: String): JsonElement = Json.parseToJsonElement(text)

fun JsonObject.str(key: String): String? = (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.content
fun JsonObject.str(key: String, fallback: String): String = str(key) ?: fallback
fun JsonObject.int(key: String): Int? = (this[key] as? JsonPrimitive)?.takeIf { !it.isString }?.let { it.intOrNull ?: it.doubleOrNull?.toInt() }
fun JsonObject.int(key: String, fallback: Int): Int = int(key) ?: fallback
fun JsonObject.long(key: String): Long? = (this[key] as? JsonPrimitive)?.takeIf { !it.isString }?.longOrNull
fun JsonObject.bool(key: String): Boolean? = (this[key] as? JsonPrimitive)?.takeIf { !it.isString }?.booleanOrNull
fun JsonObject.bool(key: String, fallback: Boolean): Boolean = bool(key) ?: fallback
fun JsonObject.obj(key: String): JsonObject? = this[key] as? JsonObject
fun JsonObject.arr(key: String): List<JsonElement> = (this[key] as? JsonArray).orEmpty()
fun JsonObject.objects(key: String): List<JsonObject> = arr(key).filterIsInstance<JsonObject>()
fun JsonObject.strings(key: String): List<String> =
    arr(key).mapNotNull { (it as? JsonPrimitive)?.takeIf { p -> p.isString }?.content }
fun JsonObject.date(key: String): Instant? = Wire.date(str(key))

val JsonElement.objects: List<JsonObject> get() = (this as? JsonArray).orEmpty().filterIsInstance<JsonObject>()

object Wire {
    fun date(text: String?): Instant? {
        if (text.isNullOrEmpty()) return null
        return runCatching { Instant.parse(text) }.getOrNull()
            ?: runCatching { OffsetDateTime.parse(text).toInstant() }.getOrNull()
    }

    /** Params for an RPC; null values (at any depth) are left out. */
    fun json(vararg pairs: Pair<String, Any?>): String = element(mapOf(*pairs)).toString()

    fun element(value: Any?): JsonElement = when (value) {
        null -> JsonNull
        is JsonElement -> value
        is String -> JsonPrimitive(value)
        is Number -> JsonPrimitive(value)
        is Boolean -> JsonPrimitive(value)
        is Map<*, *> -> JsonObject(
            value.entries.filter { it.value != null }.associate { (k, v) -> k.toString() to element(v) },
        )
        is Iterable<*> -> JsonArray(value.map { element(it) })
        else -> JsonPrimitive(value.toString())
    }
}
