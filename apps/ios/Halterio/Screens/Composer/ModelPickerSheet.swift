import SwiftUI

/// The composer's model chip: provider mark, model, effort, and a small ⚡
/// when fast mode is on. Opens the model picker.
struct ModelButton: View {
    @Binding var choice: ModelChoice
    /// The computer whose agents and models the picker lists.
    var hostID: String?
    var prominent = false
    var wraps = false

    @Environment(Workspace.self) private var workspace
    @Environment(AppModel.self) private var app
    @State private var open = false

    var body: some View {
        let summary = ModelPicking.summary(choice, catalog: workspace.catalog(host: hostID))
        Button { open = true } label: {
            HStack(spacing: 6) {
                ProviderMark(harness: choice.harness, size: prominent ? 14 : 12)
                let name = Text(summary.model).font(.ui(prominent ? 13.5 : 12.5, prominent ? .semibold : .medium))
                if let level = summary.effort {
                    let effort = Text(level).font(.ui(prominent ? 13.5 : 12.5, .medium)).foregroundStyle(Palette.faint)
                    if wraps {
                        Text("\(name) \(effort)")
                            .multilineTextAlignment(.leading)
                            .lineLimit(3)
                    } else {
                        name.lineLimit(1)
                        effort.lineLimit(1)
                    }
                } else {
                    name.lineLimit(wraps ? 3 : 1)
                }
                if summary.fast {
                    Image(systemName: "bolt.fill").font(.system(size: 9.5, weight: .semibold)).foregroundStyle(Palette.accent)
                }
            }
            .foregroundStyle(Palette.text)
            .padding(.horizontal, prominent ? 4 : 10)
            .padding(.vertical, wraps ? 4 : 0)
            .frame(minHeight: 30)
            .background(prominent ? .clear : Color.white.opacity(0.06), in: RoundedRectangle(cornerRadius: 15))
            .frame(minHeight: Metrics.minTarget)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Model: \(choice.harness.name) \(summary.model)\(summary.effort.map { ", \($0) effort" } ?? "")\(summary.fast ? ", fast" : "")")
        // A screen of its own on a phone, a dialog on an iPad.
        .pickerScreen(isPresented: $open) {
            ModelPickerSheet(choice: $choice, hostID: hostID)
        }
        .onAppear {
            // Captures open it over the composer.
            if app.demoModelPicker {
                app.demoModelPicker = false
                open = true
            }
        }
    }
}

/// The desktop's model panel on a phone (`crates/ui/src/pickers/panel.rs`,
/// the web's `ModelPicker.tsx`): a rail of agents on the left, search and
/// models on the right with the reasoning and settings under them, and fast
/// mode and the on/off options pinned at the bottom.
struct ModelPickerSheet: View {
    @Binding var choice: ModelChoice
    var hostID: String?

    @Environment(Workspace.self) private var workspace
    @Environment(\.dismiss) private var dismiss
    @State private var tab: ModelPicking.Tab?
    @State private var query = ""
    @State private var favorites: [ModelPicking.FavoriteModel] = []
    @FocusState private var searching: Bool

    private var catalog: HostCatalog? { workspace.catalog(host: hostID) }
    private var hostName: String { hostID.flatMap { workspace.host($0)?.name } ?? "this computer" }
    private var rail: [AgentDescriptor] { ModelPicking.railAgents(catalog?.agents ?? [], current: choice.wireHarness) }
    private var model: CatalogModel? { ModelPicking.selectedModel(catalog?.models(for: choice.wireHarness), choice) }
    /// The choice as the picker shows and edits it (an old `ultracode` level
    /// becomes X-High with the switch on).
    private var shown: ModelChoice { ModelPicking.upgradeUltracode(choice, model: model) }
    private var viewed: ModelPicking.Tab { tab ?? (favorites.isEmpty ? .agent(choice.wireHarness) : .favorites) }

    var body: some View {
        VStack(spacing: 0) {
            header
            Rectangle().fill(Palette.hairline).frame(height: 1)
            content
        }
        .background(Palette.panel)
        .onAppear { favorites = ModelPicking.loadFavorites(.standard) }
    }

    private var header: some View {
        HStack {
            Text("Model").font(.ui(17, .semibold)).foregroundStyle(Palette.text)
            Text(hostName).font(.ui(13.5)).foregroundStyle(Palette.faint).lineLimit(1)
            Spacer()
            Button("Done") { dismiss() }
                .keyboardShortcut(.cancelAction)
                .font(.ui(16, .semibold))
                .foregroundStyle(Palette.accent)
        }
        .padding(.horizontal, 18)
        .padding(.top, 18)
        .padding(.bottom, 12)
    }

    @ViewBuilder private var content: some View {
        if case let .failed(message) = catalog?.status, rail.isEmpty {
            Empty(symbol: "exclamationmark.triangle", title: "Couldn’t load the agents", detail: message)
        } else if catalog == nil || (catalog?.status == .loading && rail.isEmpty) {
            Empty(symbol: nil, title: "Loading agents…", detail: nil)
        } else if rail.isEmpty {
            Empty(
                symbol: "terminal", title: "No agents available",
                detail: "Turn on an installed agent in Settings → Providers on \(hostName), or install an agent’s CLI there."
            )
        } else {
            HStack(alignment: .top, spacing: 0) {
                Rail(tabs: rail, viewed: viewed) { tab = $0 }
                Rectangle().fill(Palette.hairline).frame(width: 1)
                ScrollView {
                    VStack(alignment: .leading, spacing: 0) {
                        search
                        modelList
                        Side(choice: shown, model: model, agentLadder: rail.first { $0.id == shown.wireHarness }?.reasoningLevels ?? []) {
                            choice = $0
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.bottom, 16)
                }
                .scrollDismissesKeyboard(.immediately)
            }
            Footer(choice: shown, model: model) { choice = $0 }
        }
    }

    private var search: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").font(.system(size: 13, weight: .medium)).foregroundStyle(Palette.faint)
            TextField("Search models…", text: $query)
                .font(.ui(15.5))
                .foregroundStyle(Palette.text)
                .focused($searching)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
            if !query.isEmpty {
                Button { query = "" } label: {
                    Image(systemName: "xmark.circle.fill").foregroundStyle(Palette.faint)
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Clear search")
            }
        }
        .padding(.horizontal, 12)
        .frame(height: 40)
        .background(Palette.input, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
        .padding(.top, 12)
        .padding(.bottom, 6)
    }

    @ViewBuilder private var modelList: some View {
        let rows = ModelPicking.modelRows(
            query: query, tab: viewed, agents: rail, modelsFor: { catalog?.models(for: $0) }, favorites: favorites
        )
        let twins = ModelPicking.ambiguousLabels(rows)
        if rows.isEmpty {
            Text(emptyNote)
                .font(.ui(14))
                .foregroundStyle(Palette.faint)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, 6)
                .padding(.vertical, 14)
        } else {
            VStack(spacing: 2) {
                ForEach(rows) { row in
                    ModelRowView(
                        row: row,
                        selected: row.harness == shown.wireHarness && row.model.id == model?.id,
                        starred: ModelPicking.isFavorite(favorites, harness: row.harness, model: row.model.id),
                        showDescription: twins.contains(row.model.label),
                        pick: {
                            searching = false
                            choice = ModelPicking.pick(shown, row: row)
                        },
                        star: {
                            favorites = ModelPicking.toggleFavorite(favorites, harness: row.harness, model: row.model.id)
                            ModelPicking.saveFavorites(favorites, to: .standard)
                        }
                    )
                }
            }
        }
    }

    private var emptyNote: String {
        if !query.trimmingCharacters(in: .whitespaces).isEmpty { return "No models found" }
        if viewed == .favorites { return "No starred models yet. Tap a model’s star to keep it here." }
        if case let .agent(id) = viewed, catalog?.models(for: id) == nil, catalog?.status == .loading { return "Loading models…" }
        return "No models available"
    }
}

/// Loading, an error, or no agents: one centered note.
private struct Empty: View {
    var symbol: String?
    var title: String
    var detail: String?

    var body: some View {
        VStack(spacing: 10) {
            if let symbol {
                Image(systemName: symbol).font(.system(size: 22, weight: .medium)).foregroundStyle(Palette.muted)
            } else {
                ProgressView().controlSize(.regular)
            }
            Text(title).font(.ui(16, .semibold)).foregroundStyle(Palette.text)
            if let detail {
                Text(detail).font(.ui(14)).foregroundStyle(Palette.muted).multilineTextAlignment(.center)
            }
        }
        .padding(28)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// ★ Favorites, a hairline, then one mark per agent. The viewed tab wears
/// the amber bar on the rail's edge.
private struct Rail: View {
    var tabs: [AgentDescriptor]
    var viewed: ModelPicking.Tab
    var select: (ModelPicking.Tab) -> Void

    var body: some View {
        ScrollView(showsIndicators: false) {
            VStack(spacing: 6) {
                tab(.favorites, label: "Favorites") {
                    Image(systemName: "star.fill").font(.system(size: 15, weight: .semibold)).foregroundStyle(Palette.text)
                }
                Rectangle().fill(Palette.edge).frame(width: 26, height: 1).padding(.vertical, 2)
                ForEach(tabs) { agent in
                    tab(.agent(agent.id), label: agent.name) {
                        ProviderMark(harness: agent.harness, size: 19)
                    }
                }
            }
            .padding(.vertical, 10)
        }
        .frame(width: 60)
        .background(Color.black.opacity(0.12))
    }

    private func tab(_ id: ModelPicking.Tab, label: String, @ViewBuilder mark: () -> some View) -> some View {
        let selected = viewed == id
        return Button { select(id) } label: {
            mark()
                .frame(width: 42, height: 42)
                .background(selected ? Palette.selected : .clear, in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                .frame(width: 60)
                .overlay(alignment: .trailing) {
                    if selected {
                        Capsule().fill(Palette.accent).frame(width: 3, height: 22)
                    }
                }
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

private struct ModelRowView: View {
    var row: ModelPicking.ModelRow
    var selected: Bool
    var starred: Bool
    var showDescription: Bool
    var pick: () -> Void
    var star: () -> Void

    var body: some View {
        HStack(spacing: 10) {
            Button(action: pick) {
                HStack(spacing: 10) {
                    ProviderMark(harness: LiveMapping.harness(row.harness), size: 15)
                    VStack(alignment: .leading, spacing: 1) {
                        Text(row.model.label).font(.ui(15.5, .medium)).foregroundStyle(Palette.text).lineLimit(1)
                        if showDescription, let description = row.model.description {
                            Text(description).font(.ui(12)).foregroundStyle(Palette.faint).lineLimit(1)
                        }
                    }
                    if selected {
                        Image(systemName: "checkmark").font(.system(size: 12, weight: .semibold)).foregroundStyle(Palette.muted)
                    }
                    Spacer(minLength: 0)
                }
                .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(row.model.label + (showDescription ? ", \(row.model.description ?? "")" : ""))
            .accessibilityAddTraits(selected ? .isSelected : [])
            Button(action: star) {
                Image(systemName: starred ? "star.fill" : "star")
                    .font(.system(size: 14, weight: .semibold))
                    .foregroundStyle(starred ? Palette.needsYou : Palette.faint.opacity(0.7))
                    .frame(width: 36, height: 44)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(starred ? "Unstar \(row.model.label)" : "Star \(row.model.label)")
        }
        .padding(.leading, 10)
        .background(selected ? Palette.selected : .clear, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
    }
}

/// "Reasoning" with the model's name, its levels (Default marked, a check
/// on the pick), then the other settings as rows that open their choices.
private struct Side: View {
    var choice: ModelChoice
    var model: CatalogModel?
    var agentLadder: [String]
    var change: (ModelChoice) -> Void

    var body: some View {
        let levels = ModelPicking.effortLevels(model, agentLadder: agentLadder, choice: choice)
        let fromOption = !levels.isEmpty && (model?.reasoningLevels.isEmpty ?? true) && agentLadder.isEmpty
        let settings = ModelPicking.settingOptions(model, effortFromOption: fromOption)
        if !levels.isEmpty || !settings.isEmpty {
            VStack(alignment: .leading, spacing: 10) {
                Rectangle().fill(Palette.hairline).frame(height: 1).padding(.top, 12)
                HStack {
                    Text(levels.isEmpty ? "Settings" : "Reasoning").font(.ui(14, .semibold)).foregroundStyle(Palette.muted)
                    Spacer()
                    if let model { Text(model.label).font(.ui(13.5)).foregroundStyle(Palette.faint).lineLimit(1) }
                }
                .padding(.horizontal, 6)
                if !levels.isEmpty {
                    FlowRow(spacing: 8) {
                        ForEach(levels) { level in
                            LevelChip(level: level) { change(ModelPicking.apply(level.pick, to: choice, model: model)) }
                        }
                    }
                    .padding(.horizontal, 4)
                    .accessibilityElement(children: .contain)
                    .accessibilityLabel("Reasoning effort")
                }
                ForEach(settings) { option in
                    OptionRow(option: option, chosen: ModelPicking.optionChoice(option, choice.modelOptions)) { id in
                        change(ModelPicking.withOption(choice, model: model, optionID: option.id, choiceID: id))
                    }
                }
            }
        }
    }
}

private struct LevelChip: View {
    var level: ModelPicking.EffortLevel
    var pick: () -> Void

    var body: some View {
        Button(action: pick) {
            HStack(spacing: 6) {
                if level.selected {
                    Image(systemName: "checkmark").font(.system(size: 11, weight: .bold))
                }
                Text(level.label).font(.ui(14.5, .medium))
                if level.isDefault {
                    Text("Default").font(.ui(11.5, .medium)).foregroundStyle(level.selected ? Palette.onPlate.opacity(0.7) : Palette.faint)
                }
            }
            .foregroundStyle(level.selected ? Palette.onPlate : Palette.text)
            .padding(.horizontal, 13)
            .frame(height: 36)
            .background(level.selected ? Palette.plate : Palette.selected, in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(level.label + (level.isDefault ? ", default" : ""))
        .accessibilityAddTraits(level.selected ? .isSelected : [])
    }
}

/// "Context window   200K ›": a menu of the option's choices.
private struct OptionRow: View {
    var option: ModelOption
    var chosen: String
    var choose: (String) -> Void

    var body: some View {
        Menu {
            ForEach(option.choices) { item in
                Button {
                    choose(item.id)
                } label: {
                    let title = item.id == option.defaultChoice ? "\(item.label) (default)" : item.label
                    if item.id == chosen { Label(title, systemImage: "checkmark") } else { Text(title) }
                }
            }
        } label: {
            HStack {
                Text(option.label).font(.ui(15.5, .medium)).foregroundStyle(Palette.text)
                Spacer()
                Text(option.choices.first { $0.id == chosen }?.label ?? chosen).font(.ui(15)).foregroundStyle(Palette.muted)
                Image(systemName: "chevron.right").font(.system(size: 11, weight: .semibold)).foregroundStyle(Palette.faint)
            }
            .padding(.horizontal, 6)
            .frame(minHeight: 44)
            .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .accessibilityLabel(option.label)
        .accessibilityValue(option.choices.first { $0.id == chosen }?.label ?? chosen)
    }
}

/// `Standard | ⚡ Fast` on the left, the on/off options as mono tags on the
/// right: `ultracode` with a dashed underline when off, `<ultracode/>` on an
/// amber wash when on.
private struct Footer: View {
    var choice: ModelChoice
    var model: CatalogModel?
    var change: (ModelChoice) -> Void

    var body: some View {
        let fast = ModelPicking.fastMode(model, choice.modelOptions)
        let switches = ModelPicking.switchOptions(model)
        if fast != nil || !switches.isEmpty {
            VStack(spacing: 0) {
                Rectangle().fill(Palette.hairline).frame(height: 1)
                HStack(spacing: 10) {
                    if let fast {
                        HStack(spacing: 2) {
                            segment("Standard", bolt: false, selected: !fast.fast) {
                                change(ModelPicking.withOption(choice, model: model, optionID: fast.optionID, choiceID: fast.off))
                            }
                            segment("Fast", bolt: true, selected: fast.fast) {
                                change(ModelPicking.withOption(choice, model: model, optionID: fast.optionID, choiceID: fast.on))
                            }
                        }
                        .padding(3)
                        .background(Color.black.opacity(0.18), in: RoundedRectangle(cornerRadius: 11, style: .continuous))
                        .accessibilityElement(children: .contain)
                        .accessibilityLabel("Speed")
                    }
                    Spacer()
                    ForEach(switches) { option in
                        if let values = ModelPicking.switchValues(option) {
                            let on = ModelPicking.optionChoice(option, choice.modelOptions) == values.on
                            SwitchTag(name: ModelPicking.tagName(option), on: on) {
                                change(ModelPicking.withOption(choice, model: model, optionID: option.id, choiceID: on ? values.off : values.on))
                            }
                            .accessibilityLabel(option.label)
                        }
                    }
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 10)
            }
            .background(Palette.panel)
        }
    }

    private func segment(_ title: String, bolt: Bool, selected: Bool, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            HStack(spacing: 5) {
                if bolt { Image(systemName: selected ? "bolt.fill" : "bolt").font(.system(size: 11, weight: .semibold)) }
                Text(title).font(.ui(14.5, .medium))
            }
            .foregroundStyle(selected ? Palette.text : Palette.muted)
            .padding(.horizontal, 13)
            .frame(height: 34)
            .background(selected ? Palette.selected : .clear, in: RoundedRectangle(cornerRadius: 8, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(selected ? .isSelected : [])
    }
}

private struct SwitchTag: View {
    var name: String
    var on: Bool
    var toggle: () -> Void

    var body: some View {
        Button(action: toggle) {
            Text(on ? "<\(name)/>" : name)
                .font(.uiMono(14, .medium))
                .foregroundStyle(on ? Palette.accent : Palette.muted)
                .padding(.horizontal, on ? 9 : 2)
                .padding(.vertical, 5)
                .background(on ? Palette.accent.opacity(0.16) : .clear, in: RoundedRectangle(cornerRadius: 7, style: .continuous))
                .overlay(alignment: .bottom) {
                    if !on {
                        Line()
                            .stroke(Palette.faint, style: StrokeStyle(lineWidth: 1, dash: [3, 2.5]))
                            .frame(height: 1)
                            .padding(.horizontal, 2)
                    }
                }
                .frame(minHeight: Metrics.minTarget)
                .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(.isToggle)
        .accessibilityValue(on ? "On" : "Off")
    }
}

private struct Line: Shape {
    func path(in rect: CGRect) -> Path {
        var path = Path()
        path.move(to: CGPoint(x: rect.minX, y: rect.midY))
        path.addLine(to: CGPoint(x: rect.maxX, y: rect.midY))
        return path
    }
}
