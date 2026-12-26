package dev.halterio.android.model

import java.time.Duration
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale
import kotlin.math.floor

object Formatting {
    /** Diff counts: exact below 1,000, then `1.2k` (sidebar spec §3.5). */
    fun compactCount(value: Int): String {
        if (value < 1000) return "$value"
        val thousands = value / 1000.0
        if (thousands >= 100) return "${thousands.toInt()}k"
        val rounded = floor(thousands * 10) / 10
        return if (rounded == floor(rounded)) "${rounded.toInt()}k" else String.format(Locale.US, "%.1fk", rounded)
    }

    private fun seconds(date: Instant, now: Instant): Long =
        maxOf(0, Duration.between(date, now).seconds)

    private val dayMonth = DateTimeFormatter.ofPattern("d MMM", Locale.getDefault())

    /** Short ages for rows: `now`, `4m`, `3h`, `2d`, then a date. */
    fun age(date: Instant, now: Instant = Instant.now()): String {
        val s = seconds(date, now)
        return when {
            s < 60 -> "now"
            s < 3600 -> "${s / 60}m"
            s < 86400 -> "${s / 3600}h"
            s < 86400 * 7 -> "${s / 86400}d"
            else -> dayMonth.format(date.atZone(ZoneId.systemDefault()))
        }
    }

    /** "7m ago", "3h ago", "2d ago", "just now". */
    fun ago(date: Instant, now: Instant = Instant.now()): String {
        val short = age(date, now)
        if (short == "now") return "just now"
        return if (seconds(date, now) < 86400 * 7) "$short ago" else "on $short"
    }

    /**
     * A round trip: `530 ms`, then `1.5 s`. Plain digits, never grouped for the
     * phone's region: 1518 ms read as "1.518 ms" in Spanish.
     */
    fun latency(milliseconds: Int): String {
        if (milliseconds < 1000) return "${maxOf(0, milliseconds)} ms"
        val tenths = Math.round(milliseconds / 100.0)
        return if (tenths % 10 == 0L || tenths >= 100) "${Math.round(tenths / 10.0)} s" else "${tenths / 10}.${tenths % 10} s"
    }

    /** "seen 2 h ago" for offline hosts. */
    fun lastSeen(date: Instant, now: Instant = Instant.now()): String {
        val s = seconds(date, now)
        return when {
            s < 60 -> "seen just now"
            s < 3600 -> "seen ${s / 60} min ago"
            s < 86400 -> "seen ${s / 3600} h ago"
            else -> "seen ${s / 86400} d ago"
        }
    }
}

fun String.capitalizedFirst(): String = replaceFirstChar { it.uppercase() }
