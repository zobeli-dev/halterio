// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
import SwiftUI

/// The dictation bar's movements; Android has the same. Under Reduce Motion
/// everything is one short fade.
enum DictationMotion {
    /// Small things: they arrive with a little bounce and leave faster.
    static func micro(arriving: Bool, reduced: Bool) -> Animation {
        reduced ? fade : arriving ? .spring(duration: 0.26, bounce: 0.15) : .spring(duration: 0.18, bounce: 0)
    }

    /// The composer folding to its control row, and opening again.
    static func fold(folding: Bool, reduced: Bool) -> Animation {
        reduced ? fade : .spring(duration: folding ? 0.26 : 0.34, bounce: 0)
    }

    /// The controls under the bar: out at once, back a beat after the row opens.
    static func swap(arriving: Bool, reduced: Bool) -> Animation {
        reduced ? fade : arriving ? .easeOut(duration: 0.22).delay(0.05) : .easeOut(duration: 0.14)
    }

    /// The held circle leaning after the finger.
    static let follow = Animation.interactiveSpring(duration: 0.18)

    private static let fade = Animation.easeInOut(duration: 0.2)
}
