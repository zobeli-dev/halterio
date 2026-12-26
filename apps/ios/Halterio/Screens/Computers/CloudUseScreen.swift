import SwiftUI

// "How agents use Cloud" (docs/design/cloud-providers.md §5) on the Computers
// tab: the warning that many machines run, the row that says how it is set,
// and the page behind both.

/// Many machines run: Halterio's sentence. It stops nothing; a tap opens the
/// setting.
struct CloudWarningCard: View {
    var text: String

    @Environment(AppModel.self) private var app

    var body: some View {
        Button { app.push(.cloudUse) } label: {
            HStack(alignment: .top, spacing: 10) {
                Image(systemName: "exclamationmark.triangle").foregroundStyle(Palette.warning)
                Text(text).font(.ui(13.5)).foregroundStyle(Palette.text)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
            }
            .padding(14)
            .background(Palette.panel, in: RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityElement(children: .combine)
        .accessibilityHint("Opens How agents use Cloud")
    }
}

/// "How agents use Cloud", and how it is set.
struct CloudUseCard: View {
    var use: CloudAgentUse

    @Environment(AppModel.self) private var app

    var body: some View {
        Button { app.push(.cloudUse) } label: {
            HStack(spacing: 12) {
                Image(systemName: "slider.horizontal.3")
                    .font(.system(size: 17, weight: .medium))
                    .foregroundStyle(Palette.text)
                    .frame(width: 42, height: 42)
                    .background(Color.white.opacity(0.07), in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                VStack(alignment: .leading, spacing: 2) {
                    Text("How agents use Cloud").font(.ui(16, .semibold)).foregroundStyle(Palette.text)
                    Text(cloudUsePage(set: use).summary).font(.ui(12.5)).foregroundStyle(Palette.muted)
                }
                .multilineTextAlignment(.leading)
                Spacer(minLength: 0)
                Image(systemName: "chevron.right").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.faint)
            }
            .padding(14)
            .background(Palette.panel, in: RoundedRectangle(cornerRadius: Metrics.cardRadius, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .sidebarSelection(app.isSelected(.cloudUse, in: .computers), cornerRadius: Metrics.cardRadius)
        .accessibilityElement(children: .combine)
    }
}

/// As many machines as agents need or the person's own maximum, when to warn,
/// and when idle machines stop and stopped sandboxes go.
struct CloudUseScreen: View {
    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app
    @State private var asking = false
    @State private var typed = ""

    var body: some View {
        ScrollView {
            // Gone with the account, or at an edge from before it.
            if let use = workspace.cloudUse {
                let page = cloudUsePage(set: use)
                VStack(alignment: .leading, spacing: 0) {
                    GroupLabel("Machines agents may run at once")
                    SettingsGroup {
                        choice(page.manyTitle, page.manyDetail, selected: use.maxRunning == nil) { workspace.setCloudUse(.maxRunning, nil) }
                        choice(page.mostTitle, page.mostDetail, selected: use.maxRunning != nil) { ask(use) }
                            .accessibilityHint("Asks for the number")
                    }

                    GroupLabel("Warning and savings")
                    SettingsGroup {
                        ForEach(page.rows, id: \.setting) { picked($0) }
                    }

                    if let error = workspace.cloudUseEdits.error { footer(error, Palette.danger) }
                    if let note = use.note { footer(note, Palette.faint) }
                }
                .readableWidth()
                .padding(.bottom, 40)
            }
        }
        .background(Palette.canvas)
        .screenHeader(ScreenHeader(title: "How agents use Cloud", centered: true))
        .alert("At most how many at once?", isPresented: $asking) {
            TextField("Number", text: $typed)
                // The iPad's number pad is a popover that covers the question.
                .keyboardType(UIDevice.current.userInterfaceIdiom == .pad ? .numbersAndPunctuation : .numberPad)
            Button("Cancel", role: .cancel) {}
            Button("Save") {
                if let most = parseCloudMaximum(typed: typed) { workspace.setCloudUse(.maxRunning, most) }
            }
            .disabled(parseCloudMaximum(typed: typed) == nil)
        } message: {
            Text(cloudMaximumBoundsText())
        }
        .task { await workspace.refreshAccountCloud() }
        .onAppear {
            // Captures open it with the question up.
            guard app.demoAsksMaximum, let use = workspace.cloudUse else { return }
            app.demoAsksMaximum = false
            ask(use)
        }
    }

    private func ask(_ use: CloudAgentUse) {
        typed = String(use.maxRunning ?? cloudFirstMaximum())
        asking = true
    }

    private func choice(_ title: String, _ detail: String, selected: Bool, pick: @escaping () -> Void) -> some View {
        Button(action: pick) {
            HStack(alignment: .top, spacing: 10) {
                VStack(alignment: .leading, spacing: 3) {
                    Text(title).font(.ui(15, .medium)).foregroundStyle(Palette.text)
                    Text(detail).font(.ui(12.5)).foregroundStyle(Palette.faint)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .multilineTextAlignment(.leading)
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

    private func picked(_ row: CloudUseRow) -> some View {
        SettingsRow {
            VStack(alignment: .leading, spacing: 3) {
                Text(row.title)
                Text(row.detail).font(.ui(12.5)).foregroundStyle(Palette.faint)
            }
            .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 8)
            Menu {
                Picker(row.title, selection: Binding(get: { row.value }, set: { workspace.setCloudUse(row.setting, $0) })) {
                    ForEach(row.choices, id: \.value) { Text($0.label).tag($0.value) }
                }
            } label: {
                HStack(spacing: 4) {
                    Text(row.label).lineLimit(1).fixedSize()
                    Image(systemName: "chevron.up.chevron.down").font(.system(size: 11, weight: .semibold))
                }
                .foregroundStyle(Palette.muted)
                .frame(minHeight: Metrics.minTarget)
                .contentShape(Rectangle())
            }
            .accessibilityLabel(row.title)
            .accessibilityValue(row.label)
        }
        .padding(.vertical, 11)
    }

    private func footer(_ text: String, _ color: Color) -> some View {
        Text(text)
            .font(.ui(12.5))
            .foregroundStyle(color)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 22)
            .padding(.top, 8)
    }
}
