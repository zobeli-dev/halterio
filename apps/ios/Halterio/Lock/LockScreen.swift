import SwiftUI

/// What covers the app: the wallpaper and the mark, plus Unlock while locked.
/// Without the lock (the app switcher's snapshot) it's the same picture with
/// nothing to press.
struct LockScreen: View {
    @Environment(AppLock.self) private var lock

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .top) {
                Palette.canvas.ignoresSafeArea()
                WallpaperHero(height: proxy.size.height * WallpaperHero.canvasRatio + proxy.safeAreaInsets.top)
                    .ignoresSafeArea(edges: .top)
                VStack(spacing: 14) {
                    Spacer()
                    Image("HalterioLogo")
                        .resizable()
                        .scaledToFit()
                        .frame(width: 64)
                        .accessibilityHidden(true)
                    if lock.isLocked {
                        Text("Halterio is locked")
                            .font(.ui(20, .semibold, relativeTo: .title3))
                            .foregroundStyle(Palette.text)
                        Text(lock.error ?? "Sessions keep running, and notifications still arrive.")
                            .font(.ui(14, relativeTo: .subheadline))
                            .foregroundStyle(lock.error == nil ? Palette.muted : Palette.warning)
                            .multilineTextAlignment(.center)
                            .padding(.horizontal, 40)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                    Spacer()
                    if lock.isLocked {
                        Button {
                            Task { await lock.unlock() }
                        } label: {
                            Label(lock.biometry == .none ? "Unlock" : "Unlock with \(lock.biometry.name)", systemImage: lock.biometry.symbol)
                        }
                        .buttonStyle(CapsuleButtonStyle(kind: .primary, height: 50, expand: true))
                        .disabled(lock.state.authenticating)
                        .padding(.horizontal, 32)
                        .padding(.bottom, 24)
                    }
                }
                .frame(maxWidth: .infinity)
            }
        }
        .task(id: lock.isLocked) { await lock.autoUnlock() }
        .accessibilityElement(children: .contain)
    }
}

/// Settings → Security: the lock switch and how long the app may be away.
struct LockSection: View {
    @Environment(AppLock.self) private var lock

    var body: some View {
        GroupLabel("Security")
        SettingsGroup {
            SettingsRow {
                Image(systemName: lock.biometry.symbol).foregroundStyle(Palette.muted).frame(width: 22)
                Toggle(lock.title, isOn: Binding(
                    get: { lock.isEnabled },
                    set: { on in Task { await lock.setEnabled(on) } }
                ))
                .tint(Palette.accent)
                .disabled(!lock.canTurnOn && !lock.isEnabled)
            }
            .opacity(!lock.canTurnOn && !lock.isEnabled ? 0.5 : 1)
            if lock.isEnabled {
                SettingsRow {
                    Text("Lock again")
                    Spacer()
                    Menu {
                        Picker("Lock again", selection: Binding(get: { lock.grace }, set: { lock.grace = $0 })) {
                            ForEach(LockGrace.allCases) { Text($0.title).tag($0) }
                        }
                    } label: {
                        HStack(spacing: 4) {
                            Text(lock.grace.title)
                            Image(systemName: "chevron.up.chevron.down").font(.system(size: 11, weight: .semibold))
                        }
                        .foregroundStyle(Palette.muted)
                    }
                }
            }
        }
        Text(footer)
            .font(.ui(12.5))
            .foregroundStyle(lock.canTurnOn || lock.isEnabled ? Palette.faint : Palette.warning)
            .padding(.horizontal, 22)
            .padding(.top, 8)
            .fixedSize(horizontal: false, vertical: true)
    }

    private var footer: String {
        if case let .unavailable(_, reason) = lock.availability, !lock.isEnabled { return reason }
        let check = lock.biometry == .none ? "the passcode" : lock.biometry.name
        return lock.isEnabled
            ? "Halterio asks for \(check) when it opens or comes back. Sessions keep running and notifications still arrive while it’s locked."
            : "Asks for \(check) when Halterio opens, and hides it in the app switcher."
    }
}
