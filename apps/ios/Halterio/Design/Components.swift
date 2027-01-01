import SwiftUI

/// Line 1's status: `◌ Needs you`, `● Running`, `! Failed`, blank when idle.
struct StatusLabel: View {
    var indicator: ChatIndicator
    @State private var pulse = false
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    var body: some View {
        switch indicator {
        case .awaitingInput, .completed:
            Label {
                Text(indicator == .completed ? "Done" : "Needs you")
            } icon: {
                if indicator == .completed {
                    Circle().fill(Palette.success).frame(width: 7, height: 7)
                } else {
                    Circle().trim(from: 0, to: 0.75).stroke(Palette.needsYou, lineWidth: 1.6).frame(width: 10, height: 10)
                }
            }
            .labelStyle(StatusLabelStyle())
            .foregroundStyle(indicator == .completed ? Palette.success : Palette.needsYou)
        case .working:
            Label {
                Text("Running")
            } icon: {
                Circle()
                    .fill(Palette.running)
                    .frame(width: 7, height: 7)
                    .background(Circle().fill(Palette.running.opacity(pulse ? 0 : 0.35)).scaleEffect(pulse ? 2.4 : 1))
                    .onAppear {
                        guard !reduceMotion else { return }
                        withAnimation(.easeOut(duration: 1.4).repeatForever(autoreverses: false)) { pulse = true }
                    }
            }
            .labelStyle(StatusLabelStyle())
            .foregroundStyle(Palette.running)
        case .errored:
            Label { Text("Failed") } icon: { Text("!").font(.ui(13, .bold)) }
                .labelStyle(StatusLabelStyle())
                .foregroundStyle(Palette.danger)
        case .idle:
            EmptyView()
        }
    }
}

private struct StatusLabelStyle: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 6) {
            configuration.icon
            configuration.title.font(.ui(12.5, .semibold, relativeTo: .caption))
        }
    }
}

/// 20×20 two-letter project monogram.
struct ProjectChip: View {
    var project: Project
    var size: CGFloat = 20

    var body: some View {
        if project.isNone {
            Image(systemName: "folder")
                .font(.system(size: size * 0.5, weight: .semibold))
                .foregroundStyle(Palette.muted)
                .frame(width: size, height: size)
                .background(Color.white.opacity(0.08), in: RoundedRectangle(cornerRadius: size / 4, style: .continuous))
                .accessibilityHidden(true)
        } else {
            monogram
        }
    }

    private var monogram: some View {
        let colors = ProjectPalette.pairs[ProjectPalette.index(for: project.id)]
        return Text(project.monogram)
            .font(.ui(size * 0.45, .bold))
            .foregroundStyle(colors.foreground)
            .frame(width: size, height: size)
            .background(colors.background, in: RoundedRectangle(cornerRadius: size / 4, style: .continuous))
            .accessibilityHidden(true)
    }
}

/// The desktop's provider marks; Claude tinted, the rest monochrome.
struct ProviderMark: View {
    var harness: Harness
    var size: CGFloat = 12

    var body: some View {
        Group {
            if let mark = harness.mark {
                Image(mark).renderingMode(.template).resizable()
            } else {
                Image(systemName: "cpu").resizable()
            }
        }
            .scaledToFit()
            .frame(width: size, height: size)
            .foregroundStyle(harness == .claudeCode ? Palette.claude : Palette.text)
            .accessibilityLabel(harness.name)
    }
}

/// The 18×18 mark tile at the end of a row's third line.
struct ProviderBadge: View {
    var harness: Harness

    var body: some View {
        ProviderMark(harness: harness, size: 11)
            .frame(width: 18, height: 18)
            .background(Color.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 4, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 4, style: .continuous).strokeBorder(Palette.hairline))
    }
}

/// `+adds −dels`, leaving out a zero side.
struct DiffCounts: View {
    var additions: Int
    var deletions: Int
    var font: Font = .rowMono

    var body: some View {
        HStack(spacing: 6) {
            if additions > 0 { Text("+\(Formatting.compactCount(additions))").foregroundStyle(Palette.success) }
            if deletions > 0 { Text("−\(Formatting.compactCount(deletions))").foregroundStyle(Palette.danger) }
        }
        .font(font)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(additions) lines added, \(deletions) removed")
    }
}

struct SectionHeader: View {
    var title: String
    var count: Int?
    var color: Color = Palette.muted

    var body: some View {
        HStack(spacing: 8) {
            Text(title.uppercased())
                .font(.sectionLabel)
                .tracking(0.9)
                .foregroundStyle(color)
            if let count {
                Text("\(count)")
                    .font(.ui(11, .semibold))
                    .foregroundStyle(Palette.text)
                    .padding(.horizontal, 7)
                    .padding(.vertical, 1)
                    .background(Color.white.opacity(0.12), in: Capsule())
            }
        }
        .padding(.horizontal, 20)
        .padding(.top, 16)
        .padding(.bottom, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityAddTraits(.isHeader)
    }
}

/// The large title on tab roots.
struct ScreenTitle: View {
    var text: String

    var body: some View {
        Text(text)
            .font(.largeTitle)
            .tracking(-0.6)
            .foregroundStyle(Palette.text)
            .shadow(color: .black.opacity(0.25), radius: 12, y: 1)
            .padding(.horizontal, 20)
            .padding(.top, 10)
            .padding(.bottom, 6)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityAddTraits(.isHeader)
    }
}

// MARK: Buttons

struct CapsuleButtonStyle: ButtonStyle {
    enum Kind { case primary, secondary, ghost }
    var kind: Kind = .secondary
    var height: CGFloat = 34
    var expand = false
    /// Request and answer labels must remain readable at their full length.
    var multiline = false

    @ViewBuilder
    func makeBody(configuration: Configuration) -> some View {
        let label = configuration.label
            .font(.ui(height > 40 ? 15.5 : 13.5, .semibold))
            .lineLimit(multiline ? nil : 1)
            .multilineTextAlignment(.center)
            .padding(.horizontal, kind == .ghost ? 8 : 14)
            .padding(.vertical, multiline ? 5 : 0)
            .frame(minWidth: multiline ? Metrics.minTarget : nil, maxWidth: expand ? .infinity : nil, minHeight: height)
            .foregroundStyle(foreground)
        if multiline {
            label
                .background(background(pressed: configuration.isPressed), in: RoundedRectangle(cornerRadius: height / 2))
                .opacity(configuration.isPressed && kind != .primary ? 0.75 : 1)
                .frame(minHeight: Metrics.minTarget)
                .contentShape(Rectangle())
        } else {
            label
                .background(background(pressed: configuration.isPressed), in: Capsule())
                .contentShape(Capsule())
                .opacity(configuration.isPressed && kind != .primary ? 0.75 : 1)
                .frame(minHeight: Metrics.minTarget)
        }
    }

    private var foreground: Color {
        switch kind {
        case .primary: Palette.onPlate
        case .secondary: Palette.text
        case .ghost: Palette.muted
        }
    }

    /// The primary plate is flat and darkens while pressed; the others dim.
    private func background(pressed: Bool) -> AnyShapeStyle {
        switch kind {
        case .primary: AnyShapeStyle(pressed ? Palette.platePressed : Palette.plate)
        case .secondary: AnyShapeStyle(Palette.selected)
        case .ghost: AnyShapeStyle(Color.clear)
        }
    }
}

/// Round glass button in headers (search, settings, close).
struct GlassIconButton: View {
    var systemImage: String
    var label: String
    var tint: GlassTint = .overArt
    /// A hardware keyboard's key for it (Esc for a Close).
    var shortcut: KeyboardShortcut?
    var action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: systemImage)
                .font(.system(size: 14, weight: .semibold))
                .foregroundStyle(Palette.text)
                .frame(width: 34, height: 34)
                .matteGlass(tint, in: Circle())
                .frame(width: Metrics.minTarget, height: Metrics.minTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .keyboardShortcut(shortcut)
        .accessibilityLabel(label)
    }
}

/// A glass capsule holding a label (header filters, menus).
struct GlassPill<Content: View>: View {
    var tint: GlassTint = .overArt
    @ViewBuilder var content: Content

    var body: some View {
        HStack(spacing: 6) { content }
            .font(.ui(14, .medium))
            .foregroundStyle(Palette.text)
            .padding(.horizontal, 12)
            .frame(minHeight: 34)
            .matteGlass(tint, in: Capsule())
            .frame(minHeight: Metrics.minTarget)
            .contentShape(Rectangle())
    }
}

struct Chevron: View {
    var body: some View {
        Image(systemName: "chevron.down")
            .font(.system(size: 9, weight: .bold))
            .foregroundStyle(Palette.muted)
    }
}

extension View {
    /// A tap area of at least `Metrics.minTarget` around a control drawn at
    /// `width` × `height`, without changing its size in the layout: padded
    /// out for hit testing, then padded back in.
    func hitArea(width: CGFloat, height: CGFloat? = nil) -> some View {
        let dx = max(0, (Metrics.minTarget - width) / 2)
        let dy = max(0, (Metrics.minTarget - (height ?? width)) / 2)
        return padding(.horizontal, dx).padding(.vertical, dy)
            .contentShape(Rectangle())
            .padding(.horizontal, -dx).padding(.vertical, -dy)
    }
}
