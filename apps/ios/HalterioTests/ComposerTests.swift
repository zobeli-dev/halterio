import Foundation
import ImageIO
import Testing
@testable import Halterio

/// The model picker's rules, mirroring the web's `logic.test.ts` ("picker",
/// "model picker panel").
struct ModelPickingTests {
    private func agent(_ id: String, enabled: Bool = true, installed: Bool = true, ladder: [String] = []) -> AgentDescriptor {
        AgentDescriptor(id: id, name: id, reasoningLevels: ladder, enabled: enabled, installed: installed)
    }

    private func model(_ id: String, label: String? = nil, ladder: [String] = [], options: [ModelOption] = [], description: String? = nil) -> CatalogModel {
        CatalogModel(id: id, label: label ?? id.uppercased(), description: description, reasoningLevels: ladder, options: options)
    }

    private func option(_ id: String, _ choices: [String], _ defaultChoice: String) -> ModelOption {
        ModelOption(id: id, label: id, choices: choices.map { .init(id: $0, label: $0) }, defaultChoice: defaultChoice)
    }

    private let config = ModelChoice(harness: .claudeCode, model: "A", harnessID: "claude-code", modelID: "a")

    @Test func pickingAModelKeepsTheEffortTheNewLadderHasAndDropsForeignOptions() {
        var choice = config
        choice.reasoning = "max"
        choice.modelOptions = ["context": "1m", "tier": "fast"]
        let next = model("b", ladder: ["low", "medium", "high"], options: [option("context", ["200k", "1m"], "200k")])
        let same = ModelPicking.withModel(choice, harness: "claude-code", model: next)
        #expect(same.modelID == "b")
        #expect(same.model == "B")
        #expect(same.reasoning == "high")
        #expect(same.modelOptions == ["context": "1m"])
        let other = ModelPicking.withModel(choice, harness: "codex", model: next)
        #expect(other.harness == .codex)
        #expect(other.wireHarness == "codex")
        #expect(other.modelOptions == [:])
    }

    @Test func aModelOfAnotherAgentStartsFromItsDefaults() {
        var choice = config
        choice.reasoning = "low"
        choice.modelOptions = ["contextWindow": "1m"]
        let gpt = model("gpt", ladder: ["low", "medium", "high"], options: [option("contextWindow", ["200k", "1m"], "200k")])
        let picked = ModelPicking.pick(choice, row: .init(harness: "codex", model: gpt))
        // withHarness first: the remembered effort and options don't cross over.
        #expect(picked.reasoning == "high")
        #expect(picked.modelOptions == [:])
        #expect(picked.modelID == "gpt")
        // The same agent keeps what still applies.
        let opus = model("opus", ladder: ["low", "medium", "high"], options: [option("contextWindow", ["200k", "1m"], "200k")])
        let kept = ModelPicking.pick(choice, row: .init(harness: "claude-code", model: opus))
        #expect(kept.reasoning == "low")
        #expect(kept.modelOptions == ["contextWindow": "1m"])
    }

    @Test func theRailOffersEnabledInstalledAgentsAndAlwaysTheChoicesOwn() {
        let agents = [agent("claude-code", installed: false), agent("codex"), agent("grok", enabled: false), agent("mock", enabled: false)]
        #expect(ModelPicking.railAgents(agents, current: "codex").map(\.id) == ["codex"])
        #expect(ModelPicking.railAgents(agents, current: "mock").map(\.id) == ["codex", "mock"])
        #expect(ModelPicking.railAgents(agents, current: "claude-code").map(\.id) == ["claude-code", "codex"])
    }

    @Test func switchingAgentsDropsTheOtherAgentsModelAndSettings() {
        #expect(ModelPicking.withHarness(config, harness: "claude-code") == config)
        var choice = config
        choice.reasoning = "high"
        choice.modelOptions = ["x": "y"]
        let codex = ModelPicking.withHarness(choice, harness: "codex")
        #expect(codex.wireHarness == "codex")
        #expect(codex.modelID == nil)
        #expect(codex.reasoning == nil)
        #expect(codex.modelOptions == [:])
    }

    @Test func favoritesTogglePersistAndSurviveBadStorage() throws {
        let defaults = try #require(UserDefaults(suiteName: "composer-tests-\(UUID().uuidString)"))
        var favorites = ModelPicking.toggleFavorite([], harness: "codex", model: "b")
        #expect(ModelPicking.isFavorite(favorites, harness: "codex", model: "b"))
        ModelPicking.saveFavorites(favorites, to: defaults)
        #expect(ModelPicking.loadFavorites(defaults) == [.init(harness: "codex", model: "b")])
        // The web's shape: a JSON string under the same key.
        #expect(defaults.string(forKey: "halterio.model.favorites") == #"[{"harness":"codex","model":"b"}]"#)
        favorites = ModelPicking.toggleFavorite(favorites, harness: "codex", model: "b")
        #expect(favorites.isEmpty)
        defaults.set("{nope", forKey: ModelPicking.favoritesKey)
        #expect(ModelPicking.loadFavorites(defaults).isEmpty)
        defaults.set(#"[{"harness":1},{"harness":"codex","model":"c"}]"#, forKey: ModelPicking.favoritesKey)
        #expect(ModelPicking.loadFavorites(defaults) == [.init(harness: "codex", model: "c")])
    }

    @Test func rowsListStarsFirstOnAnAgentsTabOnlyStarsOnFavoritesAndSearchStaysInTheTab() {
        let agents = [agent("claude-code"), agent("codex")]
        let lists = ["claude-code": [model("a"), model("b"), model("c")], "codex": [model("d"), model("bb")]]
        let favorites: [ModelPicking.FavoriteModel] = [.init(harness: "claude-code", model: "c"), .init(harness: "codex", model: "d")]
        func ids(_ query: String, _ tab: ModelPicking.Tab) -> [String] {
            ModelPicking.modelRows(query: query, tab: tab, agents: agents, modelsFor: { lists[$0] }, favorites: favorites)
                .map { "\($0.harness):\($0.model.id)" }
        }
        #expect(ids("", .agent("claude-code")) == ["claude-code:c", "claude-code:a", "claude-code:b"])
        #expect(ids("", .favorites) == ["claude-code:c", "codex:d"])
        #expect(ids("b", .agent("codex")) == ["codex:bb"])
        #expect(ids("zzz", .favorites) == [])
    }

    @Test func repeatedLabelsAreAmbiguous() {
        let rows: [ModelPicking.ModelRow] = [
            .init(harness: "opencode", model: model("x", label: "GLM")),
            .init(harness: "opencode", model: model("y", label: "GLM")),
            .init(harness: "opencode", model: model("z")),
        ]
        #expect(ModelPicking.ambiguousLabels(rows) == ["GLM"])
    }

    @Test func fastModeInEachOfItsShapes() throws {
        let fastMode = try #require(ModelPicking.fastModeValues(option("fastMode", ["off", "on"], "off")))
        #expect(fastMode.on == "on" && fastMode.off == "off")
        let fast = try #require(ModelPicking.fastModeValues(option("fast", ["false", "true"], "false")))
        #expect(fast.on == "true" && fast.off == "false")
        let tier = try #require(ModelPicking.fastModeValues(option("tier", ["standard", "fast"], "fast")))
        #expect(tier.on == "fast" && tier.off == "standard")
        // Codex's service tier.
        let codex = try #require(ModelPicking.fastModeValues(option("serviceTier", ["default", "fast"], "default")))
        #expect(codex.on == "fast" && codex.off == "default")
        #expect(ModelPicking.fastModeValues(option("context", ["200k", "1m"], "200k")) == nil)
        let tiered = model("a", options: [option("tier", ["standard", "fast"], "standard"), option("context", ["200k", "1m"], "200k")])
        #expect(ModelPicking.fastMode(tiered, ["tier": "fast"]) == .init(optionID: "tier", on: "fast", off: "standard", fast: true))
        #expect(ModelPicking.fastMode(tiered, [:])?.fast == false)
        #expect(ModelPicking.settingOptions(tiered, effortFromOption: false).map(\.id) == ["context"])
    }

    @Test func codexsPersistentEffortIsTheLastLevelNotASwitch() throws {
        let astra = model("gpt-6.3-astra", ladder: ["high", "ultra"], options: [option("persistent", ["off", "on"], "off")])
        #expect(ModelPicking.switchOptions(astra).isEmpty)
        #expect(ModelPicking.settingOptions(astra, effortFromOption: false).isEmpty)
        func levels(_ choice: ModelChoice) -> [ModelPicking.EffortLevel] {
            ModelPicking.effortLevels(astra, agentLadder: [], choice: choice)
        }
        func pick(_ choice: ModelChoice, _ label: String) throws -> ModelChoice {
            let level = try #require(levels(choice).first { $0.label == label })
            return ModelPicking.apply(level.pick, to: choice, model: astra)
        }
        var high = config
        high.reasoning = "high"
        high.modelOptions = [:]
        #expect(levels(high).map(\.label) == ["High", "Ultra", "Persistent"])
        #expect(levels(high).filter(\.selected).map(\.label) == ["High"])
        let on = try pick(high, "Persistent")
        #expect(on.reasoning == "high" && on.modelOptions == ["persistent": "on"])
        #expect(levels(on).filter(\.selected).map(\.label) == ["Persistent"])
        // The chip says so before the computer's catalog is here, too.
        #expect(ModelPicking.summary(on, catalog: nil).effort == "Persistent")
        // Any level turns it off, the one kept underneath too.
        #expect(try pick(on, "High").modelOptions == ["persistent": "off"])
        #expect(levels(try pick(on, "Ultra")).filter(\.selected).map(\.label) == ["Ultra"])
    }

    @Test func onOffOptionsAreSwitchesAndUltracodeSavedAsALevelOpensAsXHighWithTheSwitchOn() {
        #expect(ModelPicking.switchValues(option("ultracode", ["off", "on"], "off"))?.on == "on")
        #expect(ModelPicking.switchValues(option("ultracode", ["off", "on"], "off"))?.off == "off")
        #expect(ModelPicking.switchValues(option("thinking", ["true", "false"], "false"))?.on == "true")
        #expect(ModelPicking.switchValues(option("contextWindow", ["200k", "1m"], "200k")) == nil)
        let claude = model("claude-opus-5-5", ladder: ["low", "medium", "high", "xhigh", "max", "ultrathink"], options: [option("ultracode", ["off", "on"], "off")])
        let withContext = model("b", options: [
            option("contextWindow", ["200k", "1m"], "200k"), option("ultracode", ["off", "on"], "off"), option("fastMode", ["off", "on"], "off"),
        ])
        #expect(ModelPicking.settingOptions(withContext, effortFromOption: false).map(\.id) == ["contextWindow"])
        #expect(ModelPicking.switchOptions(withContext).map(\.id) == ["ultracode"])
        var legacy = config
        legacy.reasoning = "ultracode"
        let upgraded = ModelPicking.upgradeUltracode(legacy, model: claude)
        #expect(upgraded.reasoning == "xhigh")
        #expect(upgraded.modelOptions == ["ultracode": "on"])
        #expect(upgraded.effortLabel == "X-High")
        // A model without the switch: what it ran as, nothing more.
        #expect(ModelPicking.upgradeUltracode(legacy, model: model("gpt")).modelOptions == [:])
        // An explicit choice stays; other levels pass through.
        legacy.modelOptions = ["ultracode": "off"]
        #expect(ModelPicking.upgradeUltracode(legacy, model: claude).modelOptions == ["ultracode": "off"])
        var high = config
        high.reasoning = "high"
        #expect(ModelPicking.upgradeUltracode(high, model: claude) == high)
    }

    @Test func effortIsTheModelsLadderElseTheAgentsElseAnEffortOption() {
        var maxed = config
        maxed.reasoning = "max"
        let ladder = model("a", ladder: ["low", "medium", "high", "max"])
        let levels = ModelPicking.effortLevels(ladder, agentLadder: [], choice: maxed)
        #expect(levels.map(\.label) == ["Low", "Medium", "High", "Max"])
        #expect(levels.map(\.selected) == [false, false, false, true])
        #expect(levels.map(\.isDefault) == [false, false, true, false])
        let low = ModelPicking.apply(levels[0].pick, to: config, model: ladder)
        #expect(low.modelID == "a" && low.reasoning == "low")
        #expect(ModelPicking.effortLevels(model("a"), agentLadder: ["low", "medium"], choice: config).map(\.label) == ["Low", "Medium"])
        #expect(ModelPicking.effortLevels(nil, agentLadder: ["low"], choice: config).isEmpty)
        let effort = ModelOption(id: "effort", label: "Effort", choices: [.init(id: "l", label: "Light"), .init(id: "m", label: "Moderate")], defaultChoice: "m")
        let viaOption = ModelPicking.effortLevels(model("a", options: [effort]), agentLadder: [], choice: config)
        #expect(viaOption.map(\.label) == ["Light", "Moderate"])
        #expect(viaOption.map(\.selected) == [false, true])
        #expect(viaOption.map(\.isDefault) == [false, true])
        #expect(ModelPicking.apply(viaOption[0].pick, to: config, model: model("a", options: [effort])).modelOptions == ["effort": "l"])
        #expect(ModelPicking.settingOptions(model("a", options: [effort]), effortFromOption: true).isEmpty)
    }

    @Test func theChipSaysModelEffortAndFast() {
        let catalog = DemoComposer.catalog
        var opus = DemoComposer.opus
        #expect(ModelPicking.summary(opus, catalog: catalog) == .init(model: "Opus 5.5", effort: "High", fast: false))
        opus.modelOptions = ["fastMode": "on"]
        opus.reasoning = "ultrathink"
        #expect(ModelPicking.summary(opus, catalog: catalog) == .init(model: "Opus 5.5", effort: "Ultrathink", fast: true))
        // No reasoning saved: the model's default level.
        opus.reasoning = nil
        #expect(ModelPicking.summary(opus, catalog: catalog).effort == "High")
        // Without a catalog, the choice's own words.
        let mock = ModelChoice(harness: .other, model: "Mock", reasoning: "xhigh", harnessID: "mock")
        #expect(ModelPicking.summary(mock, catalog: nil) == .init(model: "Mock", effort: "X-High", fast: false))
        #expect(ModelPicking.reasoningLabel("minimal") == "Minimal")
        #expect(ModelPicking.reasoningLabel("turbo") == "Turbo")
    }

    @Test func modelsAndChatConfigsDecodeTheirOptions() throws {
        let json = #"""
        [{"id":"claude-opus-5-5","label":"Opus 5.5","reasoningLevels":["low","high"],
          "options":[{"id":"fastMode","label":"Fast mode","choices":[{"id":"off","label":"Off"},{"id":"on","label":"On"}],"defaultChoice":"off"}]},
         {"id":"bare","label":"Bare"}]
        """#
        let models = try Wire.decode([WireModel].self, json).map(\.model)
        #expect(models[0].options.first?.id == "fastMode")
        #expect(models[0].reasoningLevels == ["low", "high"])
        #expect(models[1].options.isEmpty)
        let config = try Wire.decode(
            WireChatConfig.self, #"{"harness":"claude-code","sandbox":"workspace-write","modelOptions":{"fastMode":"on","odd":3}}"#
        )
        #expect(config.modelOptions == ["fastMode": "on"])
    }

    @Test func aRunCarriesThePickedOptionsElseTheSessions() {
        var opus = DemoComposer.opus
        opus.modelOptions = ["fastMode": "on"]
        let config = WireChatConfig(
            harness: "claude-code", model: "claude-opus-5-5", reasoning: "max", sandbox: "workspace-write",
            modelOptions: ["ultracode": "on", "contextWindow": "1m"]
        )
        let picked = HostConnection.runRequest(prompt: "go", model: opus, access: .acceptEdits, config: config, cwd: "/w", attachments: [])
        #expect(picked["modelOptions"] as? [String: String] == ["fastMode": "on"])
        #expect(picked["reasoning"] as? String == "high")
        #expect(picked["autoApprove"] as? Bool == true)
        #expect(picked["attachments"] == nil)
        // No model from the phone: the session's own options pass through.
        let own = HostConnection.runRequest(prompt: "go", model: nil, access: nil, config: config, cwd: "/w", attachments: ["/u/a.png"])
        #expect(own["modelOptions"] as? [String: String] == ["ultracode": "on", "contextWindow": "1m"])
        #expect(own["reasoning"] as? String == "max")
        #expect(own["attachments"] as? [String] == ["/u/a.png"])
        #expect((own["prompt"] as? String)?.hasSuffix("\n- /u/a.png") == true)
    }

    @Test func aCreateChatConfigCarriesTheModelOptions() {
        var opus = DemoComposer.opus
        opus.modelOptions = ["fastMode": "on", "contextWindow": "1m"]
        let config = HostConnection.chatConfig(opus, access: .acceptEdits)
        #expect(config["modelOptions"] as? [String: String] == ["fastMode": "on", "contextWindow": "1m"])
        #expect(config["model"] as? String == "claude-opus-5-5")
        #expect(config["reasoning"] as? String == "high")
        #expect(config["harness"] as? String == "claude-code")
    }
}

/// Attachments: the web's "attachments" cases plus the trailer and upload chunks.
struct AttachmentTests {
    @Test func anyTypeOfFileGoesUpToTheEngines32MiB() {
        let max = Attachments.maxBytes
        #expect(Attachments.problem(name: "a.png", size: 10) == nil)
        #expect(Attachments.problem(name: "notes.pdf", size: 10) == nil)
        #expect(Attachments.problem(name: "fits.zip", size: max - 2) == nil)
        // The engine rounds up to whole base64 groups.
        #expect(Attachments.problem(name: "big.zip", size: max - 1) == "Couldn’t attach big.zip because it’s larger than 32 MB.")
        #expect(Attachments.problem(name: "big.png", size: max + 1) == "Couldn’t attach big.png because it’s larger than 32 MB.")
        #expect(Attachments.problem(name: "a.txt", size: 0) == "Couldn’t attach a.txt because it’s empty.")
        #expect(Attachments.problem(name: "", size: 0) == "Couldn’t attach that file because it’s empty.")
        #expect(Attachments.maxCount == 12)
    }

    @Test func photosWithoutANameAreNumbered() {
        #expect(Attachments.name(original: nil, fileExtension: "jpeg", isImage: true, index: 0) == "image-1.jpg")
        #expect(Attachments.name(original: nil, fileExtension: "png", isImage: true, index: 2) == "image-3.png")
        #expect(Attachments.name(original: "IMG_0042.HEIC", fileExtension: "jpg", isImage: true, index: 0) == "IMG_0042.jpg")
        #expect(Attachments.name(original: "shot.png", fileExtension: "png", isImage: true, index: 0) == "shot.png")
        #expect(Attachments.name(original: "spec.pdf", fileExtension: "pdf", isImage: false, index: 0) == "spec.pdf")
        #expect(Attachments.name(original: nil, fileExtension: nil, isImage: false, index: 1) == "file-2")
    }

    @Test func theTrailerIsTheDesktopsAndParsesBack() {
        let paths = ["/u/a.png", "/u/log.txt"]
        let prompt = Attachments.withAttachments("Look at these", paths: paths)
        #expect(prompt == "Look at these\n\nAttached images (local files — open them to view):\n- /u/a.png\n- /u/log.txt")
        #expect(Attachments.split(prompt).text == "Look at these")
        #expect(Attachments.split(prompt).paths == paths)
        #expect(Attachments.withAttachments("  ", paths: ["/u/a.png"]).hasPrefix("See the attached image(s).\n\n"))
        #expect(Attachments.withAttachments("", paths: ["/u/a.pdf"]).hasPrefix("See the attached file(s).\n\n"))
        #expect(Attachments.withAttachments("plain", paths: []) == "plain")
        #expect(Attachments.split("no files here").paths.isEmpty)
        // A trailer that isn't only path lines is text.
        let odd = "x\n\n\(Attachments.header)\nnot a path"
        #expect(Attachments.split(odd).text == odd)
        #expect(Attachments.isImagePath("/u/a.HEIC"))
        #expect(!Attachments.isImagePath("/u/Makefile"))
    }

    @Test func uploadsGoInChunksUnderTheRelaysLimit() {
        #expect(Attachments.chunkBytes == 510_000)
        #expect(Attachments.chunkBytes % 3 == 0)
        // 680 000 base64 characters: under the relay's 1 MiB.
        #expect(Data(count: Attachments.chunkBytes).base64EncodedString().count == 680_000)
        #expect(Attachments.chunkCount(size: 0) == 1)
        #expect(Attachments.chunkCount(size: 510_000) == 1)
        #expect(Attachments.chunkCount(size: 510_001) == 2)
        let data = Data((0 ..< 1_200_000).map { UInt8($0 % 251) })
        let chunks = (0 ..< Attachments.chunkCount(size: data.count)).map { Attachments.chunk(data, seq: $0) }
        #expect(chunks.map(\.count) == [510_000, 510_000, 180_000])
        #expect(chunks.reduce(Data(), +) == data)
        // Chunks encode on their own and join to the whole file's base64.
        #expect(chunks.map { $0.base64EncodedString() }.joined() == data.base64EncodedString())
    }

    @Test func heicPhotosBecomeJpegAndPngsStay() throws {
        let png = DemoComposer.sampleImage(size: CGSize(width: 40, height: 30))
        let kept = try #require(Attachments.preparePhoto(png))
        #expect(kept.fileExtension == "png")
        #expect(kept.data == png)
        #expect(Attachments.preparePhoto(Data("not an image".utf8)) == nil)
        // A HEIC made here, when the simulator can encode one.
        guard let heic = Self.heic(from: png) else { return }
        let converted = try #require(Attachments.preparePhoto(heic))
        #expect(converted.fileExtension == "jpg")
        #expect(converted.data.starts(with: [0xFF, 0xD8]))
    }

    private static func heic(from png: Data) -> Data? {
        guard let source = CGImageSourceCreateWithData(png as CFData, nil) else { return nil }
        let out = NSMutableData()
        guard let destination = CGImageDestinationCreateWithData(out, "public.heic" as CFString, 1, nil) else { return nil }
        CGImageDestinationAddImageFromSource(destination, source, 0, nil)
        return CGImageDestinationFinalize(destination) ? out as Data : nil
    }
}

/// The "/" list, after the web's `invocationRows` and the "/" popup.
struct SlashCommandTests {
    @Test func theListShowsWhileTheFirstWordIsTyped() {
        #expect(SlashCommands.query("/") == "")
        #expect(SlashCommands.query("/comp") == "comp")
        #expect(SlashCommands.query("/compact ") == nil)
        #expect(SlashCommands.query("/review 214") == nil)
        #expect(SlashCommands.query("fix /usr") == nil)
        #expect(SlashCommands.query("") == nil)
    }

    @Test func commandsThenSkillsWithACommandEachNameOnce() {
        let rows = SlashCommands.rows(
            commands: [
                WireSlashCommand(name: "compact", description: "Free up context"),
                WireSlashCommand(name: "review", description: "Review", inputHint: "pr"),
                WireSlashCommand(name: "compact", description: "again"),
            ],
            skills: [
                WireSkill(name: "deploy", description: "Ship it", command: "deploy"),
                WireSkill(name: "notes", description: "No command"),
                WireSkill(name: "off", enabled: false, command: "off"),
                WireSkill(name: "review-skill", command: "review"),
            ]
        )
        #expect(rows.map(\.label) == ["/compact", "/review", "/deploy"])
        #expect(rows[1].inputHint == "pr")
        #expect(rows[2].isSkill)
    }

    @Test func filteringRanksPrefixesFirst() {
        let rows = DemoComposer.slashRows
        #expect(SlashCommands.filter(rows, query: "").count == rows.count)
        #expect(SlashCommands.filter(rows, query: "c").map(\.name).prefix(3) == ["compact", "clear", "cost"])
        #expect(SlashCommands.filter(rows, query: "rev").map(\.name) == ["review"])
        #expect(SlashCommands.filter(rows, query: "zz").isEmpty)
    }

    @Test func tappingARowReplacesTheTokenAndStartPutsASlashFirst() {
        let compact = SlashRow(name: "compact", description: "")
        #expect(SlashCommands.apply(compact, to: "/co") == "/compact ")
        #expect(SlashCommands.apply(compact, to: "/") == "/compact ")
        #expect(SlashCommands.apply(compact, to: "/re keep this") == "/compact keep this")
        #expect(SlashCommands.start("hello") == "/hello")
        #expect(SlashCommands.start("/x") == "/x")
        #expect(SlashCommands.start("") == "/")
    }

    @Test func commandsAndSkillsDecodeLeniently() throws {
        let commands = try Wire.decode([WireSlashCommand].self, #"[{"name":"compact"},{"name":"review","description":"R","inputHint":"pr"}]"#)
        #expect(commands.map(\.name) == ["compact", "review"])
        #expect(commands[0].description.isEmpty)
        let skills = try Wire.decode(
            [WireSkill].self,
            #"[{"name":"deploy","path":"/s","description":"D","enabled":true,"command":{"name":"deploy","harness":"claude-code"}}]"#
        )
        #expect(skills[0].command?.name == "deploy")
    }
}

/// The composer against the demo: a send with files lands in the transcript
/// with its trailer, and the files' bytes come back for the thumbnails.
@MainActor
struct ComposerDemoTests {
    @Test func sendingFilesShowsThemInTheTranscript() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let thread = try #require(workspace.threads.first { $0.indicator == .idle && !$0.archived })
        let image = ComposerAttachment(name: "image-1.png", data: DemoComposer.sampleImage(size: CGSize(width: 20, height: 20)), isImage: true)
        try await workspace.send("What’s wrong here?", attachments: [image], to: thread.id)
        let last = try #require(workspace.transcripts[thread.id]?.last { if case .user = $0 { true } else { false } })
        guard case let .user(_, text) = last else { Issue.record("no user message"); return }
        let message = Attachments.split(text)
        #expect(message.text == "What’s wrong here?")
        #expect(message.paths.count == 1)
        #expect(message.paths[0].hasSuffix("/image-1.png"))
        #expect(try await workspace.attachment(message.paths[0], threadID: thread.id) == image.data)
        #expect(workspace.uploads[thread.id] == nil)
    }

    @Test func theSlashListIsCachedPerComputerAgentAndPlace() async {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let host = workspace.hosts[0].id
        #expect(workspace.cachedSlashRows(hostID: host, harness: "claude-code", threadID: "fix-auth", spaceID: nil) == nil)
        await workspace.loadSlashRows(hostID: host, harness: "claude-code", threadID: "fix-auth", spaceID: nil)
        #expect(workspace.cachedSlashRows(hostID: host, harness: "claude-code", threadID: "fix-auth", spaceID: nil)?.first?.name == "compact")
        #expect(workspace.cachedSlashRows(hostID: host, harness: "codex", threadID: "fix-auth", spaceID: nil) == nil)
    }
}
