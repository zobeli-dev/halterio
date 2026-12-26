import SwiftUI

/// Settings → Notifications (docs/design/mobile-app.md §4.9): what notifies,
/// from which computers, the Live Activity, and what iOS allows.
struct NotificationsScreen: View {
    @Environment(NotificationSettings.self) private var settings
    @Environment(Workspace.self) private var workspace
    @Environment(\.scenePhase) private var scenePhase

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                if settings.permission == .denied {
                    deniedCard.padding(.top, 12)
                }

                GroupLabel("Notify me when a session")
                SettingsGroup {
                    ForEach(NotificationCategory.allCases) { category in
                        switchRow(
                            category.title, detail: category.detail,
                            isOn: settings.isOn(category),
                            disabled: settings.permission == .denied
                        ) { on in Task { await settings.set(category, on) } }
                    }
                }

                GroupLabel("Computers")
                if workspace.hosts.isEmpty {
                    SettingsGroup {
                        SettingsRow { Text("No computers yet").foregroundStyle(Palette.muted); Spacer() }
                    }
                } else {
                    SettingsGroup {
                        ForEach(workspace.hosts) { host in
                            switchRow(
                                host.name, symbol: host.kind.symbol,
                                isOn: settings.isOn(computer: host.id),
                                disabled: settings.permission == .denied
                            ) { on in Task { await settings.set(computer: host.id, on) } }
                        }
                    }
                }
                footnote("A computer that’s off here never notifies, whatever the switches above say.")

                GroupLabel("Lock screen")
                SettingsGroup {
                    switchRow(
                        "Live Activity", detail: "How many sessions run and need you, and the two latest running.",
                        isOn: settings.liveActivity && settings.activitiesAllowed,
                        disabled: !settings.activitiesAllowed
                    ) { settings.setLiveActivity($0) }
                }
                if !settings.activitiesAllowed {
                    footnote("Live Activities are off for Halterio in iOS Settings.")
                }

                footnote(
                    "Halterio notifies while it’s open or was just in use: there’s no push service yet. "
                        + "Soon after you leave the app iOS suspends it, and from then on nothing arrives "
                        + "and the Live Activity stops updating until you open Halterio again. "
                        + "Answering a request from the lock screen asks for Face ID or your passcode."
                )
                .padding(.top, 10)
                .padding(.bottom, 40)
            }
            .readableWidth()
        }
        .background(Palette.canvas)
        .screenHeader(ScreenHeader(title: "Notifications", centered: true))
        .task { await settings.refresh() }
        .onChange(of: scenePhase) { _, phase in
            // Back from iOS Settings.
            if phase == .active { Task { await settings.refresh() } }
        }
    }

    private var deniedCard: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Image(systemName: "bell.slash").foregroundStyle(Palette.needsYou)
                Text("Notifications are off").font(.ui(15, .semibold))
            }
            Text("iOS doesn’t let Halterio notify you. Turn notifications on for Halterio in iOS Settings, then come back.")
                .font(.ui(13.5))
                .foregroundStyle(Palette.muted)
                .fixedSize(horizontal: false, vertical: true)
            Button("Open iOS Settings") { settings.openSystemSettings() }
                .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 38))
                .padding(.top, 2)
        }
        .foregroundStyle(Palette.text)
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.requestFill, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .padding(.horizontal, 16)
    }

    private func switchRow(
        _ title: String, detail: String? = nil, symbol: String? = nil, isOn: Bool, disabled: Bool,
        set: @escaping (Bool) -> Void
    ) -> some View {
        SettingsRow {
            if let symbol {
                Image(systemName: symbol).foregroundStyle(Palette.muted).frame(width: 22)
            }
            Toggle(isOn: Binding(get: { isOn }, set: set)) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(title)
                    if let detail {
                        Text(detail)
                            .font(.ui(12.5))
                            .foregroundStyle(Palette.faint)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .padding(.vertical, detail == nil ? 0 : 8)
            }
            .tint(Palette.accent)
            .disabled(disabled)
            .opacity(disabled ? 0.5 : 1)
        }
    }

    private func footnote(_ text: String) -> some View {
        Text(text)
            .font(.ui(12.5))
            .foregroundStyle(Palette.faint)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 22)
            .padding(.top, 8)
    }
}
