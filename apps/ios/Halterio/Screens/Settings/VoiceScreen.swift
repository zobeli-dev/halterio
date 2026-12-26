import SwiftUI

/// Settings → Voice: where dictation is turned into words, this phone or one
/// of the person's computers, and what leaves the phone either way.
struct VoiceScreen: View {
    @Environment(AppModel.self) private var app

    var body: some View {
        let voice = app.voice
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                GroupLabel("Transcribe on")
                SettingsGroup {
                    choice(.thisPhone, title: "This phone", detail: "Speech is recognized on this phone. Nothing leaves it.")
                    choice(
                        .computer, title: "Another computer",
                        detail: "The recording goes to that computer over your Halterio connection, is transcribed there, and isn’t kept."
                    )
                }

                if voice.settings.mode == .computer {
                    GroupLabel("Computer")
                    if voice.computers.isEmpty {
                        SettingsGroup {
                            SettingsRow { Text("No computers yet").foregroundStyle(Palette.muted); Spacer() }
                        }
                    } else {
                        SettingsGroup {
                            ForEach(voice.computers) { host in
                                computerRow(host)
                            }
                        }
                    }
                    Text("The computer needs the speech model, downloaded in Halterio’s Settings → Voice on that computer.")
                        .font(.ui(12.5))
                        .foregroundStyle(Palette.faint)
                        .padding(.horizontal, 22)
                        .padding(.top, 8)
                }
            }
            .readableWidth()
            .padding(.bottom, 40)
        }
        .background(Palette.canvas)
        .screenHeader(ScreenHeader(title: "Voice", centered: true))
        .sensoryFeedback(.selection, trigger: voice.settings)
        .task(id: voice.settings.mode) {
            if voice.settings.mode == .computer { await voice.checkReadiness() }
        }
    }

    private func choice(_ mode: VoiceMode, title: String, detail: String) -> some View {
        let selected = app.voice.settings.mode == mode
        return Button { app.voice.settings.mode = mode } label: {
            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.ui(15, .medium)).foregroundStyle(Palette.text)
                    Text(detail)
                        .font(.ui(12.5))
                        .foregroundStyle(Palette.faint)
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                Image(systemName: "checkmark")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(Palette.accent)
                    .opacity(selected ? 1 : 0)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    private func computerRow(_ host: Host) -> some View {
        let voice = app.voice
        let selected = voice.settings.computerID == host.id
        let status = voice.status(host)
        return Button { voice.settings.computerID = host.id } label: {
            HStack(alignment: .center, spacing: 10) {
                Image(systemName: host.kind.symbol).foregroundStyle(Palette.muted).frame(width: 22)
                VStack(alignment: .leading, spacing: 2) {
                    Text(host.name).font(.ui(15, .medium)).foregroundStyle(Palette.text)
                    Text(status.label)
                        .font(.ui(12.5))
                        .foregroundStyle(color(status))
                        .fixedSize(horizontal: false, vertical: true)
                }
                Spacer(minLength: 8)
                Image(systemName: "checkmark")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(Palette.accent)
                    .opacity(selected ? 1 : 0)
            }
            .padding(.horizontal, 14)
            .padding(.vertical, 10)
            .frame(minHeight: 52)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(selected ? [.isButton, .isSelected] : .isButton)
    }

    private func color(_ status: ComputerVoiceStatus) -> Color {
        switch status {
        case .ready: Palette.success
        case .offline, .checking: Palette.faint
        case .needsUpdate, .unavailable: Palette.warning
        }
    }
}
