import Foundation

/// The model picker's rules, ported from the web app (`apps/web/src/ui/composer/logic.ts`,
/// `lib/model/view.ts`) and the desktop panel (`crates/ui/src/pickers/`). Pure, so each
/// rule is tested without a view (`ModelPickingTests`, after `logic.test.ts`).
enum ModelPicking {
    // MARK: Reasoning words

    static let reasoningLabels: [String: String] = [
        "minimal": "Minimal", "low": "Low", "medium": "Medium", "high": "High", "xhigh": "X-High",
        "max": "Max", "ultra": "Ultra", "ultracode": "Ultracode", "ultrathink": "Ultrathink",
    ]

    /// A level's words; one this app doesn't know yet, capitalized.
    static func reasoningLabel(_ level: String) -> String {
        reasoningLabels[level] ?? (level.prefix(1).uppercased() + level.dropFirst())
    }

    /// pickers.rs: the remembered level when the ladder has it, else `high`,
    /// else `medium`, else the ladder's first, else none.
    static func defaultReasoning(_ ladder: [String], remembered: String? = nil) -> String? {
        if let remembered, ladder.contains(remembered) { return remembered }
        if ladder.contains("high") { return "high" }
        if ladder.contains("medium") { return "medium" }
        return ladder.first
    }

    /// Drop option selections the model doesn't offer.
    static func resolveModelOptions(_ model: CatalogModel?, _ selected: [String: String]) -> [String: String] {
        var out: [String: String] = [:]
        for option in model?.options ?? [] {
            if let chosen = selected[option.id], option.choices.contains(where: { $0.id == chosen }) { out[option.id] = chosen }
        }
        return out
    }

    // MARK: Picking

    /// The model the choice means: its own, else (no model id) the one with
    /// its label, else the catalog's first.
    static func selectedModel(_ models: [CatalogModel]?, _ choice: ModelChoice) -> CatalogModel? {
        guard let models, !models.isEmpty else { return nil }
        if let id = choice.modelID { return models.first { $0.id == id } }
        return models.first { $0.label == choice.model } ?? models.first
    }

    /// Pick a model (and its agent): keep the effort when the new ladder has
    /// it, keep options of the same agent the model offers.
    static func withModel(_ choice: ModelChoice, harness: String, model: CatalogModel) -> ModelChoice {
        let sameAgent = harness == choice.wireHarness
        var next = choice
        next.harness = LiveMapping.harness(harness)
        next.harnessID = harness
        next.modelID = model.id
        next.model = model.label
        next.reasoning = defaultReasoning(model.reasoningLevels, remembered: choice.reasoning)
        next.modelOptions = resolveModelOptions(model, sameAgent ? choice.modelOptions : [:])
        return next
    }

    /// Another agent: model, effort and options go back to its defaults, so
    /// nothing from the other agent lingers.
    static func withHarness(_ choice: ModelChoice, harness: String) -> ModelChoice {
        guard harness != choice.wireHarness else { return choice }
        return ModelChoice(harness: LiveMapping.harness(harness), model: "Default", harnessID: harness)
    }

    /// A row tapped: a model of another agent starts from that model's
    /// defaults (`withHarness`, then `withModel`).
    static func pick(_ choice: ModelChoice, row: ModelRow) -> ModelChoice {
        withModel(withHarness(choice, harness: row.harness), harness: row.harness, model: row.model)
    }

    static func withReasoning(_ choice: ModelChoice, model: CatalogModel?, level: String) -> ModelChoice {
        var next = choice
        if let model { next.modelID = model.id; next.model = model.label }
        next.reasoning = level
        return next
    }

    static func withOption(_ choice: ModelChoice, model: CatalogModel?, optionID: String, choiceID: String) -> ModelChoice {
        var next = choice
        if let model { next.modelID = model.id; next.model = model.label }
        var options = resolveModelOptions(model, choice.modelOptions)
        options[optionID] = choiceID
        next.modelOptions = options
        return next
    }

    /// The choice an option shows: the selection when the model offers it,
    /// else the default.
    static func optionChoice(_ option: ModelOption, _ selected: [String: String]) -> String {
        if let chosen = selected[option.id], option.choices.contains(where: { $0.id == chosen }) { return chosen }
        return option.defaultChoice
    }

    /// The rail's agents: enabled and installed, plus the choice's own.
    static func railAgents(_ agents: [AgentDescriptor], current: String) -> [AgentDescriptor] {
        agents.filter { ($0.enabled && $0.installed) || $0.id == current }
    }

    // MARK: Favorites, kept by this phone

    struct FavoriteModel: Codable, Sendable, Hashable {
        var harness: String
        var model: String
    }

    static let favoritesKey = "halterio.model.favorites"

    static func loadFavorites(_ defaults: UserDefaults) -> [FavoriteModel] {
        guard let raw = defaults.string(forKey: favoritesKey) ?? defaults.data(forKey: favoritesKey).flatMap({ String(data: $0, encoding: .utf8) }),
              let list = try? JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [Any] else { return [] }
        return list.compactMap { item in
            guard let object = item as? [String: Any], let harness = object["harness"] as? String,
                  let model = object["model"] as? String else { return nil }
            return FavoriteModel(harness: harness, model: model)
        }
    }

    static func saveFavorites(_ favorites: [FavoriteModel], to defaults: UserDefaults) {
        let encoder = JSONEncoder()
        encoder.outputFormatting = .sortedKeys
        guard let data = try? encoder.encode(favorites) else { return }
        defaults.set(String(decoding: data, as: UTF8.self), forKey: favoritesKey)
    }

    static func isFavorite(_ favorites: [FavoriteModel], harness: String, model: String) -> Bool {
        favorites.contains { $0.harness == harness && $0.model == model }
    }

    static func toggleFavorite(_ favorites: [FavoriteModel], harness: String, model: String) -> [FavoriteModel] {
        isFavorite(favorites, harness: harness, model: model)
            ? favorites.filter { $0.harness != harness || $0.model != model }
            : favorites + [FavoriteModel(harness: harness, model: model)]
    }

    // MARK: The model list

    enum Tab: Hashable, Sendable {
        case favorites
        case agent(String)
    }

    struct ModelRow: Hashable, Sendable, Identifiable {
        var harness: String
        var model: CatalogModel
        var id: String { "\(harness)\u{0}\(model.id)" }
    }

    /// The rows listed (pickers.rs `scoped_model_rows`). The search stays in
    /// the viewed tab; without one, an agent's tab lists its stars first.
    static func modelRows(
        query: String, tab: Tab, agents: [AgentDescriptor], modelsFor: (String) -> [CatalogModel]?, favorites: [FavoriteModel]
    ) -> [ModelRow] {
        var rows: [ModelRow] = []
        for agent in agents {
            if case let .agent(id) = tab, agent.id != id { continue }
            for model in modelsFor(agent.id) ?? [] {
                if tab == .favorites, !isFavorite(favorites, harness: agent.id, model: model.id) { continue }
                rows.append(ModelRow(harness: agent.id, model: model))
            }
        }
        if !query.trimmingCharacters(in: .whitespaces).isEmpty {
            return filterRank(query, rows) { "\($0.model.label) \($0.model.description ?? "") \($0.model.id)" }
        }
        if tab == .favorites { return rows }
        let starred = rows.filter { isFavorite(favorites, harness: $0.harness, model: $0.model.id) }
        return starred + rows.filter { !starred.contains($0) }
    }

    /// Labels that repeat in a list: those rows show their description.
    static func ambiguousLabels(_ rows: [ModelRow]) -> Set<String> {
        var seen = Set<String>()
        var twice = Set<String>()
        for row in rows {
            if !seen.insert(row.model.label).inserted { twice.insert(row.model.label) }
        }
        return twice
    }

    /// Prefix matches, then word starts, then anywhere, then letters in order.
    static func filterRank<T>(_ query: String, _ items: [T], name: (T) -> String) -> [T] {
        let q = query.trimmingCharacters(in: .whitespaces).lowercased()
        guard !q.isEmpty else { return items }
        var scored: [(item: T, score: Int, at: Int)] = []
        for (at, item) in items.enumerated() {
            let n = name(item).lowercased()
            let score: Int
            if let range = n.range(of: q) {
                if range.lowerBound == n.startIndex {
                    score = 0
                } else {
                    let before = n[n.index(before: range.lowerBound)]
                    score = " -_:./".contains(before) ? 1 : 2
                }
            } else {
                var wanted = q.makeIterator()
                var next = wanted.next()
                for ch in n where ch == next { next = wanted.next() }
                guard next == nil else { continue }
                score = 3
            }
            scored.append((item, score, at))
        }
        return scored.sorted { ($0.score, $0.at) < ($1.score, $1.at) }.map(\.item)
    }

    // MARK: Effort, fast mode, switches

    /// Options that are really the effort ladder.
    static let effortOptionIDs = ["effort", "reasoning", "reasoning_effort"]

    /// A fast-mode option's on and off choices (pickers.rs `fast_mode_values`).
    static func fastModeValues(_ option: ModelOption) -> (on: String, off: String)? {
        let has = { (id: String) in option.choices.contains { $0.id == id } }
        let on: String
        if option.id == "fastMode" || option.id == "fast_mode", has("on") {
            on = "on"
        } else if option.id == "fast", has("true") {
            on = "true"
        } else if has("fast") {
            on = "fast"
        } else {
            return nil
        }
        let off = option.defaultChoice != on && has(option.defaultChoice)
            ? option.defaultChoice
            : option.choices.first { $0.id != on }?.id
        guard let off else { return nil }
        return (on: on, off: off)
    }

    struct FastMode: Hashable, Sendable {
        var optionID: String
        var on: String
        var off: String
        var fast: Bool
    }

    /// The model's Standard | Fast switch, when it has one.
    static func fastMode(_ model: CatalogModel?, _ selected: [String: String]) -> FastMode? {
        for option in model?.options ?? [] {
            if let values = fastModeValues(option) {
                return FastMode(optionID: option.id, on: values.on, off: values.off, fast: optionChoice(option, selected) == values.on)
            }
        }
        return nil
    }

    struct EffortLevel: Hashable, Sendable, Identifiable {
        enum Pick: Hashable, Sendable {
            case reasoning(String)
            case option(id: String, choice: String)
            case persistent
        }

        var label: String
        var selected: Bool
        var isDefault: Bool
        var pick: Pick
        var id: String { label }
    }

    /// The reasoning list (compact.rs `compact_effort`): the model's ladder,
    /// else its agent's, else an option that is an effort ladder.
    static func effortLevels(_ model: CatalogModel?, agentLadder: [String], choice: ModelChoice) -> [EffortLevel] {
        let ladder = model.map { $0.reasoningLevels.isEmpty ? agentLadder : $0.reasoningLevels } ?? []
        if !ladder.isEmpty {
            let persistent = persistentPicked(model, choice.modelOptions)
            let current = persistent ? nil : defaultReasoning(ladder, remembered: choice.reasoning)
            let fallback = defaultReasoning(ladder)
            var levels = ladder.map { level in
                EffortLevel(label: reasoningLabel(level), selected: level == current, isDefault: level == fallback, pick: .reasoning(level))
            }
            if offersPersistent(model) {
                levels.append(EffortLevel(label: persistentLabel, selected: persistent, isDefault: false, pick: .persistent))
            }
            return levels
        }
        guard let option = model?.options.first(where: { effortOptionIDs.contains($0.id) && $0.choices.count > 1 }) else { return [] }
        let current = optionChoice(option, choice.modelOptions)
        return option.choices.map { item in
            EffortLevel(
                label: item.label, selected: item.id == current, isDefault: item.id == option.defaultChoice,
                pick: .option(id: option.id, choice: item.id)
            )
        }
    }

    static func apply(_ pick: EffortLevel.Pick, to choice: ModelChoice, model: CatalogModel?) -> ModelChoice {
        switch pick {
        case let .reasoning(level):
            withReasoning(
                persistentPicked(model, choice.modelOptions)
                    ? withOption(choice, model: model, optionID: persistentOption, choiceID: "off") : choice,
                model: model, level: level
            )
        case let .option(id, value): withOption(choice, model: model, optionID: id, choiceID: value)
        case .persistent: withOption(choice, model: model, optionID: persistentOption, choiceID: "on")
        }
    }

    /// Codex's `persistent` effort. It travels as an on/off option, because
    /// apps up to 0.13.0 can't read a level they don't know, but it takes the
    /// level's place: the reasoning list shows it last.
    static let persistentOption = "persistent"
    static let persistentLabel = "Persistent"

    private static func offersPersistent(_ model: CatalogModel?) -> Bool {
        model?.options.contains { $0.id == persistentOption && $0.choices.contains { $0.id == "on" } } ?? false
    }

    private static func persistentPicked(_ model: CatalogModel?, _ selected: [String: String]) -> Bool {
        offersPersistent(model) && selected[persistentOption] == "on"
    }

    /// An on/off option's two choices (Ultracode, Thinking).
    static func switchValues(_ option: ModelOption) -> (on: String, off: String)? {
        guard option.choices.count == 2 else { return nil }
        let ids = option.choices.map(\.id)
        for (on, off) in [("on", "off"), ("true", "false")] where ids.contains(on) && ids.contains(off) {
            return (on, off)
        }
        return nil
    }

    /// Claude's ultracode switch; an effort level before Claude Code 2.1.322.
    static let ultracodeOption = "ultracode"

    /// A choice saved at the old `ultracode` level, as the picker shows and
    /// edits it: X-High with the model's ultracode switch on.
    static func upgradeUltracode(_ choice: ModelChoice, model: CatalogModel?) -> ModelChoice {
        guard choice.reasoning == "ultracode" else { return choice }
        var next = choice
        next.reasoning = "xhigh"
        let switchable = model?.options.contains { $0.id == ultracodeOption } ?? false
        if switchable, next.modelOptions[ultracodeOption] == nil { next.modelOptions[ultracodeOption] = "on" }
        return next
    }

    /// Options listed as rows ("Context window 200K ›"): not the effort
    /// ladder, fast mode or the switches, which have their own controls.
    static func settingOptions(_ model: CatalogModel?, effortFromOption: Bool) -> [ModelOption] {
        (model?.options ?? []).filter { option in
            fastModeValues(option) == nil && switchValues(option) == nil
                && !(effortFromOption && effortOptionIDs.contains(option.id) && option.choices.count > 1)
        }
    }

    /// The on/off options: tags at the footer's right end.
    static func switchOptions(_ model: CatalogModel?) -> [ModelOption] {
        (model?.options ?? []).filter { $0.id != persistentOption && fastModeValues($0) == nil && switchValues($0) != nil }
    }

    /// The tag's text: `ultracode`, `thinking`.
    static func tagName(_ option: ModelOption) -> String {
        option.label.lowercased().filter { !$0.isWhitespace }
    }

    // MARK: The composer's chip

    struct Summary: Hashable, Sendable {
        var model: String
        var effort: String?
        var fast: Bool
    }

    /// What the chip says: the model, the effort picked (or the model's
    /// default), and whether fast mode is on.
    static func summary(_ saved: ModelChoice, catalog: HostCatalog?) -> Summary {
        let model = selectedModel(catalog?.models(for: saved.wireHarness), saved)
        let choice = upgradeUltracode(saved, model: model)
        let ladder = catalog?.agent(choice.wireHarness)?.reasoningLevels ?? []
        let effort = effortLevels(model, agentLadder: ladder, choice: choice).first { $0.selected }?.label
            ?? (model == nil && choice.modelOptions[persistentOption] == "on" ? persistentLabel : choice.effortLabel)
        return Summary(
            model: model?.label ?? choice.model,
            effort: effort,
            fast: fastMode(model, choice.modelOptions)?.fast ?? false
        )
    }
}
