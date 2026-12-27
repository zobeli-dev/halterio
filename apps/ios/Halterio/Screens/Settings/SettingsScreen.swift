import PhotosUI
import SwiftUI

/// The Settings tab: the Halterio account, a row per page, then About.
struct SettingsScreen: View {
    @Environment(AppModel.self) private var app
    @Environment(AccountModel.self) private var account
    @Environment(\.openURL) private var openURL

    var body: some View {
        TabRootScroll(heroHeight: 380) {
            Color.clear.frame(height: Metrics.minTarget)
            ScreenTitle(text: "Settings")
            VStack(alignment: .leading, spacing: 0) {
                AccountSection()

                GroupLabel("App")
                SettingsGroup {
                    Button { app.push(.notifications) } label: {
                        SettingsRow {
                            Image(systemName: "bell").foregroundStyle(Palette.muted).frame(width: 22)
                            Text("Notifications")
                            Spacer()
                            Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                        }
                    }
                    .buttonStyle(.plain)
                    .background(app.isSelected(.notifications, in: .settings) ? Palette.selected : .clear)
                    Button { app.push(.voice) } label: {
                        SettingsRow {
                            Image(systemName: "mic").foregroundStyle(Palette.muted).frame(width: 22)
                            Text("Voice")
                            Spacer()
                            Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                        }
                    }
                    .buttonStyle(.plain)
                    .background(app.isSelected(.voice, in: .settings) ? Palette.selected : .clear)
                    Button { app.push(.appearance) } label: {
                        SettingsRow {
                            Image(systemName: "paintpalette").foregroundStyle(Palette.muted).frame(width: 22)
                            Text("Appearance")
                            Spacer()
                            Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                        }
                    }
                    .buttonStyle(.plain)
                    .background(app.isSelected(.appearance, in: .settings) ? Palette.selected : .clear)
                }

                LockSection()

                GroupLabel("About")
                SettingsGroup {
                    SettingsRow {
                        Text("Version")
                        Spacer()
                        Text(Bundle.main.versionString).foregroundStyle(Palette.muted)
                    }
                    SettingsRow {
                        Text("Data")
                        Spacer()
                        Text(app.workspace.isDemo ? "Demo workspace" : account.isSignedIn ? "Account and paired computers" : "Paired computers")
                            .foregroundStyle(Palette.muted)
                    }
                    Button { openURL(HalterioSite.privacy) } label: {
                        SettingsRow {
                            Text("Privacy policy")
                            Spacer()
                            Image(systemName: "arrow.up.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
                        }
                    }
                    .buttonStyle(.plain)
                    .accessibilityHint("Opens halterio.com")
                }
            }
        }
    }
}

extension Bundle {
    var versionString: String {
        let version = infoDictionary?["CFBundleShortVersionString"] as? String ?? "?"
        let build = infoDictionary?["CFBundleVersion"] as? String ?? "?"
        return "\(version) (\(build))"
    }
}

/// Settings → Appearance: the desktop's background settings on the phone.
struct AppearanceScreen: View {
    @Environment(WallpaperStore.self) private var wallpaper
    @State private var pick: PhotosPickerItem?
    @State private var adjusting = false
    @State private var error: String?
    @State private var confirmRemove = false

    var body: some View {
        @Bindable var wallpaper = wallpaper
        ScrollView {
            VStack(alignment: .leading, spacing: 0) {
                SettingsGroup {
                    SettingsRow {
                        Text("Theme")
                        Spacer()
                        Text("Halterio Dark").foregroundStyle(Palette.muted)
                    }
                    SettingsRow {
                        Text("Glass")
                        Spacer()
                        Picker("Glass", selection: $wallpaper.glass) {
                            ForEach(WallpaperStore.Glass.allCases) { Text($0.rawValue).tag($0) }
                        }
                        .pickerStyle(.segmented)
                        .frame(width: 170)
                    }
                }
                .padding(.top, 12)

                GroupLabel("Background")
                preview
                if wallpaper.hasImage {
                    effects
                }

                let pickTitle = wallpaper.hasImage ? "Choose another image" : "Choose from Photos"
                SettingsGroup {
                    PhotosPicker(selection: $pick, matching: .images, photoLibrary: .shared()) {
                        HStack(spacing: 10) {
                            Text(pickTitle)
                            Spacer()
                            Image(systemName: "photo.on.rectangle")
                        }
                    }
                    .buttonStyle(.plain)
                    .font(.ui(15, .medium))
                    .foregroundStyle(Palette.text)
                    .padding(.horizontal, 14)
                    .frame(minHeight: 48)
                    if wallpaper.hasImage {
                        SettingsRow {
                            Toggle("Tint glass from image", isOn: $wallpaper.tintGlass)
                                .tint(Palette.accent)
                        }
                        Button { confirmRemove = true } label: {
                            SettingsRow { Text("Remove background").foregroundStyle(Palette.danger); Spacer() }
                        }
                        .buttonStyle(.plain)
                    }
                }
                .padding(.top, 14)

                Text("The image stays on this phone. It shows behind New session and at the top of Sessions, Computers and Settings.")
                    .font(.ui(12.5))
                    .foregroundStyle(Palette.faint)
                    .padding(.horizontal, 22)
                    .padding(.top, 8)
                    .padding(.bottom, 40)
            }
            .readableWidth()
        }
        .background(Palette.canvas)
        .screenHeader(ScreenHeader(title: "Appearance", centered: true))
        .sheet(isPresented: $adjusting) { FramingEditor() }
        .alert("Couldn’t use that image", isPresented: Binding(get: { error != nil }, set: { if !$0 { error = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(error ?? "")
        }
        .confirmationDialog("Remove the background image?", isPresented: $confirmRemove, titleVisibility: .visible) {
            Button("Remove", role: .destructive) { wallpaper.remove() }
        }
        .onChange(of: pick) { _, item in
            guard let item else { return }
            Task {
                do {
                    guard let data = try await item.loadTransferable(type: Data.self) else { throw WallpaperError.unreadable }
                    try await wallpaper.setImage(data: data)
                } catch {
                    self.error = error.localizedDescription
                }
                pick = nil
            }
        }
    }

    /// The canvas in miniature: hero, cutout and a composer outline.
    private var preview: some View {
        GeometryReader { proxy in
            let composer = CGRect(x: 28, y: proxy.size.height - 82, width: proxy.size.width - 56, height: 46)
            ZStack(alignment: .topLeading) {
                Palette.canvas
                WallpaperHero(height: proxy.size.height, cutout: composer)
                RoundedRectangle(cornerRadius: 15, style: .continuous)
                    .fill(Color.clear)
                    .matteGlass(.overArt, in: RoundedRectangle(cornerRadius: 15, style: .continuous))
                    .frame(width: composer.width, height: composer.height)
                    .offset(x: composer.minX, y: composer.minY)
                if !wallpaper.hasImage {
                    Text("No background")
                        .font(.ui(14, .medium))
                        .foregroundStyle(Palette.faint)
                        .frame(maxWidth: .infinity, maxHeight: .infinity)
                }
            }
        }
        .frame(height: 190)
        .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Palette.edge))
        .overlay(alignment: .topTrailing) {
            if wallpaper.hasImage {
                Button("Adjust") { adjusting = true }
                    .font(.ui(13, .medium))
                    .foregroundStyle(Palette.text)
                    .padding(.horizontal, 12)
                    .frame(height: 30)
                    .matteGlass(.overArt, in: Capsule())
                    .padding(10)
            }
        }
        .padding(.horizontal, 16)
        .accessibilityElement(children: .contain)
        .accessibilityLabel("Background preview")
    }

    private var effects: some View {
        HStack(spacing: 8) {
            ForEach(WallpaperEffect.allCases) { effect in
                let selected = wallpaper.effect == effect
                Button {
                    wallpaper.effect = effect
                } label: {
                    VStack(spacing: 6) {
                        Group {
                            if let thumbnail = wallpaper.thumbnails[effect] {
                                Image(uiImage: thumbnail).resizable().interpolation(.none).scaledToFill()
                            } else {
                                Palette.panel
                            }
                        }
                        .frame(maxWidth: .infinity)
                        .aspectRatio(1, contentMode: .fit)
                        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
                        .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Palette.edge))
                        .padding(3)
                        .overlay(RoundedRectangle(cornerRadius: 15, style: .continuous).strokeBorder(selected ? Palette.text : .clear, lineWidth: 2))
                        Text(effect.label)
                            .font(.ui(11.5, .medium))
                            .foregroundStyle(selected ? Palette.text : Palette.muted)
                    }
                }
                .buttonStyle(.plain)
                .accessibilityLabel(effect.label)
                .accessibilityAddTraits(selected ? .isSelected : [])
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 10)
        .sensoryFeedback(.selection, trigger: wallpaper.effect)
    }
}

/// Drag to pan and pinch to zoom, on the New thread canvas proportions.
struct FramingEditor: View {
    @Environment(WallpaperStore.self) private var wallpaper
    @Environment(\.dismiss) private var dismiss
    @State private var adjustment = WallpaperAdjustment()
    @State private var dragStart: WallpaperAdjustment?
    @State private var zoomStart: Double?

    var body: some View {
        GeometryReader { proxy in
            let height = proxy.size.height * WallpaperHero.canvasRatio
            let bounds = CGSize(width: proxy.size.width, height: height)
            ZStack(alignment: .top) {
                Palette.canvas.ignoresSafeArea()
                WallpaperHero(height: height, adjustment: adjustment)
                VStack {
                    HStack {
                        Button("Cancel") { dismiss() }
                            .keyboardShortcut(.cancelAction)
                        Spacer()
                        Text("Adjust").font(.ui(16, .semibold))
                        Spacer()
                        Button("Done") {
                            wallpaper.adjustment = adjustment
                            dismiss()
                        }
                        .fontWeight(.semibold)
                    }
                    .font(.ui(16))
                    .foregroundStyle(Palette.text)
                    .padding(.horizontal, 20)
                    .padding(.top, 16)
                    Spacer()
                    Text("Drag to move, pinch to zoom")
                        .font(.ui(13, .medium))
                        .foregroundStyle(Palette.muted)
                        .padding(.bottom, 30)
                    Button("Reset") { adjustment = WallpaperAdjustment() }
                        .buttonStyle(CapsuleButtonStyle(kind: .secondary, height: 40))
                        .padding(.bottom, 20)
                }
            }
            .contentShape(Rectangle())
            .gesture(
                DragGesture()
                    .onChanged { value in
                        let start = dragStart ?? adjustment
                        dragStart = start
                        if let source = wallpaper.sourceSize {
                            adjustment = WallpaperFraming.panned(start, by: value.translation, source: source, bounds: bounds)
                        }
                    }
                    .onEnded { _ in dragStart = nil }
                    .simultaneously(with: MagnifyGesture()
                        .onChanged { value in
                            let start = zoomStart ?? adjustment.zoom
                            zoomStart = start
                            adjustment.zoom = start * value.magnification
                            adjustment = adjustment.normalized
                        }
                        .onEnded { _ in zoomStart = nil })
            )
        }
        .onAppear { adjustment = wallpaper.adjustment }
        .presentationBackground(Palette.canvas)
    }
}
