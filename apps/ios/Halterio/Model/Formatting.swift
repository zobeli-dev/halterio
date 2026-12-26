import Foundation

enum Formatting {
    /// Diff counts: exact below 1,000, then `1.2k` (sidebar spec §3.5).
    static func compactCount(_ value: Int) -> String {
        guard value >= 1000 else { return "\(value)" }
        let thousands = Double(value) / 1000
        if thousands >= 100 { return "\(Int(thousands))k" }
        let rounded = (thousands * 10).rounded(.down) / 10
        return rounded == rounded.rounded() ? "\(Int(rounded))k" : String(format: "%.1fk", rounded)
    }

    /// Short ages for rows: `now`, `4m`, `3h`, `2d`, then a date.
    static func age(_ date: Date, now: Date = .now) -> String {
        let seconds = max(0, now.timeIntervalSince(date))
        switch seconds {
        case ..<60: return "now"
        case ..<3600: return "\(Int(seconds / 60))m"
        case ..<86400: return "\(Int(seconds / 3600))h"
        case ..<(86400 * 7): return "\(Int(seconds / 86400))d"
        default: return date.formatted(.dateTime.day().month(.abbreviated))
        }
    }

    /// "7m ago", "3h ago", "2d ago", "just now".
    static func ago(_ date: Date, now: Date = .now) -> String {
        let short = age(date, now: now)
        if short == "now" { return "just now" }
        return now.timeIntervalSince(date) < 86400 * 7 ? "\(short) ago" : "on \(short)"
    }

    /// A round trip: `530 ms`, then `1.5 s`. Plain digits: a number put
    /// in a `Text` is grouped for the phone's region, and 1518 ms read as
    /// "1.518 ms" in Spanish.
    static func latency(milliseconds: Int) -> String {
        guard milliseconds >= 1000 else { return "\(max(0, milliseconds)) ms" }
        let tenths = (Double(milliseconds) / 100).rounded()
        return tenths.truncatingRemainder(dividingBy: 10) == 0 || tenths >= 100
            ? "\(Int(tenths / 10)) s"
            : "\(Int(tenths) / 10).\(Int(tenths) % 10) s"
    }

    /// "seen 2 h ago" for offline hosts.
    static func lastSeen(_ date: Date, now: Date = .now) -> String {
        let seconds = max(0, now.timeIntervalSince(date))
        switch seconds {
        case ..<60: return "seen just now"
        case ..<3600: return "seen \(Int(seconds / 60)) min ago"
        case ..<86400: return "seen \(Int(seconds / 3600)) h ago"
        default: return "seen \(Int(seconds / 86400)) d ago"
        }
    }
}
