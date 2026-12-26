import SwiftUI

/// The composer's mic, beside Send: tap to record, tap to stop. While it
/// records it shows the time and a stop square; while the words are being
/// made, a spinner. It also takes the finished words into `draft`.
struct DictationButton: View {
    /// A session's id, or `Dictation.newSession`.
    var composer: String
    @Binding var draft: String

    @Environment(AppModel.self) private var app

    var body: some View {
        let voice = app.voice
        Group {
            switch voice.phase {
            case let .recording(recording, since) where recording == composer:
                Button { voice.stop() } label: {
                    HStack(spacing: 7) {
                        Circle().fill(Palette.danger).frame(width: 7, height: 7)
                        TimelineView(.periodic(from: since, by: 1)) { context in
                            Text(Dictation.elapsed(context.date.timeIntervalSince(since)))
                                .font(.uiMono(13, .medium))
                                .monospacedDigit()
                        }
                        RoundedRectangle(cornerRadius: 2.5).fill(Palette.text).frame(width: 10, height: 10)
                    }
                    .foregroundStyle(Palette.text)
                    .padding(.horizontal, 11)
                    .frame(height: 34)
                    .background(Palette.danger.opacity(0.16), in: Capsule())
                    .overlay(Capsule().strokeBorder(Palette.danger.opacity(0.35)))
                    .frame(minHeight: Metrics.minTarget)
                    .contentShape(Capsule())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Stop dictating")
            case let .transcribing(transcribing) where transcribing == composer:
                ProgressView()
                    .controlSize(.small)
                    .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                    .accessibilityElement()
                    .accessibilityLabel("Transcribing")
            default:
                Button { voice.tap(composer: composer, draft: draft) } label: {
                    Image(systemName: "mic")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(Palette.text)
                        .frame(width: 34, height: 34)
                        .background(Color.white.opacity(0.08), in: Circle())
                        .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                        .contentShape(Circle())
                }
                .buttonStyle(.plain)
                .disabled(voice.phase != .idle)
                .opacity(voice.phase == .idle ? 1 : 0.4)
                .accessibilityLabel("Dictate")
            }
        }
        .onAppear {
            voice.composerAppeared(composer)
            voice.runDemoScript(composer: composer, draft: &draft)
        }
        .onDisappear { voice.composerDisappeared(composer) }
        .onChange(of: voice.delivery) { _, delivery in
            if let delivery, let text = voice.accept(delivery, composer: composer, draft: draft) {
                draft = text
            }
        }
        .sensoryFeedback(.start, trigger: voice.phase.isRecording(composer))
    }
}

/// Why a dictation added nothing, or what went wrong; × or the next
/// recording clears it.
struct DictationNotice: View {
    var composer: String

    @Environment(AppModel.self) private var app

    var body: some View {
        if let notice = app.voice.notice, notice.composer == composer {
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                Image(systemName: "mic.slash").font(.system(size: 11, weight: .semibold))
                Text(notice.text)
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                Button { app.voice.dismissNotice() } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 10, weight: .bold))
                        .frame(width: 28, height: 28)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Dismiss")
            }
            .font(.ui(12.5))
            .foregroundStyle(Palette.muted)
            .accessibilityElement(children: .contain)
        }
    }
}

extension VoiceModel.Phase {
    func isRecording(_ composer: String) -> Bool {
        if case let .recording(recording, _) = self { return recording == composer }
        return false
    }
}
