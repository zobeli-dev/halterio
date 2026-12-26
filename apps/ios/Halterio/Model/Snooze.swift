import Foundation

/// Snoozed sessions on the phone (docs/design/inbox.md, T1 and T21). A
/// snooze hides a session from the list until a time; it waits on the
/// Snoozed shelf and comes back on its own, or early when it asks a question.
/// Snoozes are the account's `snooze:<chatId>` rows, so the desktop and the
/// phone hide the same sessions. The rules and the presets are
/// `crates/mobile-link`'s (`snoozedShelf`, `snoozePresets`, …), shared with
/// Android and ported from the desktop; this side owns the calendar.
enum Snooze {
    /// One choice of the Snooze sheet: "Tomorrow", ending "Tomorrow 9:00".
    struct Choice: Identifiable, Hashable, Sendable {
        var label: String
        var until: Date
        /// When it ends, as the shelf will say it.
        var ends: String
        var id: String { label }
        /// "This evening · 18:00", "Tomorrow · 9:00".
        var title: String {
            let detail = ends.hasPrefix(label + " ") ? String(ends.dropFirst(label.count + 1)) : ends
            return "\(label) · \(detail)"
        }
    }

    static func millis(_ date: Date) -> Int64 { Int64((date.timeIntervalSince1970 * 1000).rounded()) }

    static func date(millis: Int64) -> Date { Date(timeIntervalSince1970: Double(millis) / 1000) }

    /// `date` on the phone's wall clock.
    static func local(_ date: Date, calendar: Calendar = .current) -> LocalTime {
        let parts = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: date)
        return LocalTime(
            year: Int32(parts.year ?? 1970), month: UInt32(parts.month ?? 1), day: UInt32(parts.day ?? 1),
            hour: UInt32(parts.hour ?? 0), minute: UInt32(parts.minute ?? 0)
        )
    }

    /// A wall-clock time back to an instant, in the phone's time zone.
    static func date(_ time: LocalTime, calendar: Calendar = .current) -> Date? {
        calendar.date(from: DateComponents(
            year: Int(time.year), month: Int(time.month), day: Int(time.day), hour: Int(time.hour), minute: Int(time.minute)
        ))
    }

    /// The desktop's presets: In 1 hour, This evening (before 17:00),
    /// Tomorrow, Next week (not on Sundays).
    static func choices(now: Date = .now, calendar: Calendar = .current) -> [Choice] {
        snoozePresets(now: local(now, calendar: calendar)).compactMap { preset in
            let until: Date? = switch preset.ends {
            case let .after(minutes): now.addingTimeInterval(Double(minutes) * 60)
            case let .at(time): date(time, calendar: calendar)
            }
            guard let until, until > now else { return nil }
            return Choice(label: preset.label, until: until, ends: wakeLabel(until, now: now, calendar: calendar))
        }
    }

    /// `18:00`, `Tomorrow 9:00`, `Mon 9:00`, `Nov 3`.
    static func wakeLabel(_ until: Date, now: Date = .now, calendar: Calendar = .current) -> String {
        snoozeWakeLabel(until: local(until, calendar: calendar), now: local(now, calendar: calendar))
    }
}

/// A session on the Snoozed shelf and when it comes back.
struct SnoozedThread: Identifiable, Hashable, Sendable {
    var thread: ThreadSummary
    var until: Date
    var id: String { thread.id }
}
