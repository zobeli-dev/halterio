import ActivityKit
import SwiftUI
import WidgetKit

@main
struct HalterioWidgets: WidgetBundle {
    var body: some Widget {
        SessionsLiveActivity()
    }
}

/// The Live Activity's lock-screen banner and Dynamic Island (§4.9). The app
/// writes it while it runs; after iOS suspends the app it stays as it was,
/// and once stale it says when it was last right.
struct SessionsLiveActivity: Widget {
    var body: some WidgetConfiguration {
        ActivityConfiguration(for: SessionsActivityAttributes.self) { context in
            LockScreenView(state: context.state, isStale: context.isStale)
                .activityBackgroundTint(Palette.canvas.opacity(0.92))
                .activitySystemActionForegroundColor(Palette.text)
        } dynamicIsland: { context in
            let state = context.state
            return DynamicIsland {
                DynamicIslandExpandedRegion(.leading) {
                    CountLabel(count: state.running, symbol: "circle.dotted", color: Palette.running, label: "running")
                        .padding(.leading, 4)
                }
                DynamicIslandExpandedRegion(.trailing) {
                    if state.needsYou > 0 {
                        CountLabel(count: state.needsYou, symbol: "hand.raised.fill", color: Palette.needsYou, label: "need you")
                            .padding(.trailing, 4)
                    }
                }
                DynamicIslandExpandedRegion(.bottom) {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(state.sessions) { session in
                            SessionLine(session: session, compact: true)
                        }
                    }
                    .padding(.horizontal, 4)
                }
            } compactLeading: {
                HStack(spacing: 4) {
                    Image(systemName: "circle.dotted").foregroundStyle(Palette.running)
                    Text("\(state.running)").font(.system(size: 14, weight: .semibold).monospacedDigit())
                }
            } compactTrailing: {
                if state.needsYou > 0 {
                    HStack(spacing: 3) {
                        Image(systemName: "hand.raised.fill")
                        Text("\(state.needsYou)").font(.system(size: 14, weight: .semibold).monospacedDigit())
                    }
                    .foregroundStyle(Palette.needsYou)
                }
            } minimal: {
                Text("\(state.needsYou > 0 ? state.needsYou : state.running)")
                    .font(.system(size: 14, weight: .semibold).monospacedDigit())
                    .foregroundStyle(state.needsYou > 0 ? Palette.needsYou : Palette.running)
            }
            .widgetURL(state.sessions.first?.url)
            .keylineTint(Palette.running)
        }
    }
}

private struct LockScreenView: View {
    var state: SessionsActivityAttributes.ContentState
    var isStale: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 10) {
                Image(uiImage: UIImage(named: "logo") ?? UIImage())
                    .resizable()
                    .scaledToFit()
                    .frame(width: 18, height: 18)
                Text(summary)
                    .font(.ui(14, .semibold))
                    .foregroundStyle(Palette.text)
                Spacer(minLength: 0)
                if isStale {
                    Text("As of \(state.updatedAt.formatted(date: .omitted, time: .shortened))")
                        .font(.ui(12))
                        .foregroundStyle(Palette.faint)
                }
            }
            ForEach(state.sessions) { session in
                if let url = session.url {
                    Link(destination: url) { SessionLine(session: session, compact: false) }
                } else {
                    SessionLine(session: session, compact: false)
                }
            }
        }
        .padding(16)
    }

    private var summary: String {
        let running = "\(state.running) running"
        guard state.needsYou > 0 else { return running }
        return "\(running) · \(state.needsYou) need\(state.needsYou == 1 ? "s" : "") you"
    }
}

private struct SessionLine: View {
    var session: SessionsActivityAttributes.Session
    var compact: Bool

    var body: some View {
        HStack(alignment: .firstTextBaseline, spacing: 8) {
            Circle()
                .fill(Palette.running)
                .frame(width: 7, height: 7)
                .alignmentGuide(.firstTextBaseline) { $0[.bottom] - 1 }
            VStack(alignment: .leading, spacing: 2) {
                Text(session.title)
                    .font(.ui(compact ? 13.5 : 14.5, .medium))
                    .foregroundStyle(Palette.text)
                    .lineLimit(1)
                let detail = session.activity ?? session.place
                if !detail.isEmpty {
                    Text(detail)
                        .font(session.activity != nil ? .uiMono(compact ? 11.5 : 12) : .ui(compact ? 12 : 12.5))
                        .foregroundStyle(Palette.muted)
                        .lineLimit(1)
                }
            }
            Spacer(minLength: 0)
        }
    }
}

private struct CountLabel: View {
    var count: Int
    var symbol: String
    var color: Color
    var label: String

    var body: some View {
        HStack(spacing: 5) {
            Image(systemName: symbol).foregroundStyle(color)
            Text("\(count)").font(.system(size: 17, weight: .semibold).monospacedDigit())
            Text(label).font(.ui(13)).foregroundStyle(Palette.muted)
        }
    }
}
