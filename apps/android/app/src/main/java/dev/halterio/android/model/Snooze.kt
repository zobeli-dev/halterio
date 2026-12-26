package dev.halterio.android.model

import dev.halterio.android.link.ffi.LocalTime
import dev.halterio.android.link.ffi.SnoozeWhen
import dev.halterio.android.link.ffi.snoozePresets
import dev.halterio.android.link.ffi.snoozeWakeLabel
import java.time.Instant
import java.time.LocalDateTime
import java.time.ZoneId

/**
 * Snoozed sessions on the phone (docs/design/inbox.md, T1 and T21). A snooze
 * hides a session from the list until a time; it waits on the Snoozed shelf
 * and comes back on its own, or early when it asks a question. Snoozes are
 * the account's `snooze:<chatId>` rows, so the desktop and the phone hide the
 * same sessions. The rules and the presets are `crates/mobile-link`'s
 * (`snoozedShelf`, `snoozePresets`, …), shared with iOS and ported from the
 * desktop; this side owns the calendar.
 */
object Snooze {
    /** One choice of the Snooze sheet: "Tomorrow", ending "Tomorrow 9:00". */
    data class Choice(val label: String, val until: Instant, val ends: String) {
        /** When it ends, without repeating the label: "9:00" for Tomorrow. */
        val detail: String
            get() = if (ends.startsWith("$label ")) ends.removePrefix("$label ") else ends

        /** "This evening · 18:00", "Tomorrow · 9:00". */
        val title: String
            get() = "$label · $detail"
    }

    /** `at` on the phone's wall clock. */
    fun local(at: Instant, zone: ZoneId = ZoneId.systemDefault()): LocalTime {
        val time = at.atZone(zone)
        return LocalTime(time.year, time.monthValue.toUInt(), time.dayOfMonth.toUInt(), time.hour.toUInt(), time.minute.toUInt())
    }

    /** A wall-clock time back to an instant, in the phone's time zone. */
    fun instant(time: LocalTime, zone: ZoneId = ZoneId.systemDefault()): Instant? = runCatching {
        LocalDateTime.of(time.year, time.month.toInt(), time.day.toInt(), time.hour.toInt(), time.minute.toInt())
            .atZone(zone).toInstant()
    }.getOrNull()

    /** The desktop's presets: In 1 hour, This evening (before 17:00), Tomorrow, Next week (not on Sundays). */
    fun choices(now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): List<Choice> =
        snoozePresets(local(now, zone)).mapNotNull { preset ->
            val until = when (val ends = preset.ends) {
                is SnoozeWhen.After -> now.plusSeconds(ends.minutes.toLong() * 60)
                is SnoozeWhen.At -> instant(ends.time, zone)
            }
            if (until == null || !until.isAfter(now)) null else Choice(preset.label, until, wakeLabel(until, now, zone))
        }

    /** `18:00`, `Tomorrow 9:00`, `Mon 9:00`, `Nov 3`. */
    fun wakeLabel(until: Instant, now: Instant = Instant.now(), zone: ZoneId = ZoneId.systemDefault()): String =
        snoozeWakeLabel(local(until, zone), local(now, zone))
}

/** A session on the Snoozed shelf and when it comes back. */
data class SnoozedThread(val thread: ThreadSummary, val until: Instant) {
    val id: String get() = thread.id
}
