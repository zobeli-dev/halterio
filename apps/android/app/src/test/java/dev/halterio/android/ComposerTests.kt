package dev.halterio.android

import dev.halterio.android.link.LiveMapping
import dev.halterio.android.link.WireChatConfig
import dev.halterio.android.link.WireEntry
import dev.halterio.android.link.parseJson
import dev.halterio.android.model.AgentCatalog
import dev.halterio.android.model.AgentInfo
import dev.halterio.android.model.Attachments
import dev.halterio.android.model.CatalogModel
import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.DemoData
import dev.halterio.android.model.DraftAttachment
import dev.halterio.android.model.FavoriteModel
import dev.halterio.android.model.Harness
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.ModelOption
import dev.halterio.android.model.ModelPicker
import dev.halterio.android.model.OptionChoice
import dev.halterio.android.model.PickerTab
import dev.halterio.android.model.SlashCommands
import dev.halterio.android.model.SlashPlace
import dev.halterio.android.model.SlashRow
import dev.halterio.android.model.Staging
import dev.halterio.android.model.TranscriptEntry
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runTest
import kotlinx.serialization.json.JsonObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

/** The model picker's rules, as the web app's logic.test.ts "picker" and "model picker panel" pin them. */
class ModelPickerTests {
    private fun agent(id: String, enabled: Boolean = true, installed: Boolean = true, ladder: List<String> = emptyList()) =
        AgentInfo(id, id, ladder, enabled, installed)

    private fun m(id: String, label: String = id.uppercase(), ladder: List<String> = emptyList(), options: List<ModelOption> = emptyList()) =
        CatalogModel(id, label, null, ladder, options)

    private fun opt(id: String, choices: List<String>, default: String) = ModelOption(id, id, choices.map { OptionChoice(it, it) }, default)

    private val config = ModelChoice(Harness.ClaudeCode, "A", null, harnessId = "claude-code", modelId = "a")

    @Test fun pickingAModelKeepsTheEffortTheNewLadderHasAndDropsForeignOptions() {
        val start = config.copy(reasoning = "max", modelOptions = mapOf("context" to "1m", "tier" to "fast"))
        val model = CatalogModel("b", "B", null, listOf("low", "medium", "high"), listOf(ModelOption("context", "Context window", listOf(OptionChoice("200k", "200k"), OptionChoice("1m", "1M")), "200k")))
        val same = ModelPicker.withModel(start, "claude-code", model)
        assertEquals("b", same.modelId)
        assertEquals("B", same.model)
        assertEquals("high", same.reasoning)
        assertEquals(mapOf("context" to "1m"), same.modelOptions)
        val other = ModelPicker.pick(start, "codex", model)
        assertEquals("codex", other.wireHarness)
        assertEquals(Harness.Codex, other.harness)
        assertEquals("b", other.modelId)
        assertEquals(emptyMap<String, String>(), other.modelOptions)
        // Another agent's model starts from its defaults, not the old effort.
        assertEquals("high", other.reasoning)
    }

    @Test fun theRailOffersEnabledInstalledAgentsAndAlwaysTheChoicesOwn() {
        val agents = listOf(agent("claude-code", installed = false), agent("codex"), agent("grok", enabled = false))
        assertEquals(listOf("codex"), ModelPicker.railAgents(agents, "codex").map { it.id })
        assertEquals(listOf("claude-code", "codex"), ModelPicker.railAgents(agents, "claude-code").map { it.id })
    }

    @Test fun switchingAgentsDropsTheOtherAgentsModelAndSettings() {
        assertSame(config, ModelPicker.withHarness(config, "claude-code"))
        val switched = ModelPicker.withHarness(config.copy(reasoning = "high", modelOptions = mapOf("x" to "y")), "codex")
        assertEquals("codex", switched.wireHarness)
        assertNull(switched.modelId)
        assertNull(switched.reasoning)
        assertEquals(emptyMap<String, String>(), switched.modelOptions)
    }

    @Test fun favoritesToggleRoundTripAndSurviveBadStorage() {
        var favs = ModelPicker.toggleFavorite(emptyList(), "codex", "b")
        assertTrue(ModelPicker.isFavorite(favs, "codex", "b"))
        assertEquals(listOf(FavoriteModel("codex", "b")), ModelPicker.decodeFavorites(ModelPicker.encodeFavorites(favs)))
        // The web's shape exactly, so one key reads the same everywhere.
        assertEquals("""[{"harness":"codex","model":"b"}]""", ModelPicker.encodeFavorites(favs))
        favs = ModelPicker.toggleFavorite(favs, "codex", "b")
        assertEquals(emptyList<FavoriteModel>(), favs)
        assertEquals(emptyList<FavoriteModel>(), ModelPicker.decodeFavorites("{nope"))
        assertEquals(emptyList<FavoriteModel>(), ModelPicker.decodeFavorites(null))
        assertEquals(listOf(FavoriteModel("codex", "c")), ModelPicker.decodeFavorites("""[{"harness":1},{"harness":"codex","model":"c"}]"""))
    }

    @Test fun rowsListStarsFirstOnAnAgentsTabOnlyStarsOnFavoritesAndAQueryStaysInTheTab() {
        val agents = listOf(agent("claude-code"), agent("codex"))
        val catalog = AgentCatalog(agents, mapOf("claude-code" to listOf(m("a"), m("b"), m("c")), "codex" to listOf(m("d"), m("bb"))))
        val favs = listOf(FavoriteModel("claude-code", "c"), FavoriteModel("codex", "d"))
        fun ids(query: String, tab: PickerTab) = ModelPicker.modelRows(query, tab, agents, catalog, favs).map { "${it.harness}:${it.model.id}" }
        assertEquals(listOf("claude-code:c", "claude-code:a", "claude-code:b"), ids("", PickerTab.Agent("claude-code")))
        assertEquals(listOf("claude-code:c", "codex:d"), ids("", PickerTab.Favorites))
        assertEquals(listOf("codex:bb"), ids("b", PickerTab.Agent("codex")))
        assertEquals(emptyList<String>(), ids("zzz", PickerTab.Favorites))
    }

    @Test fun repeatedLabelsAreAmbiguous() {
        val rows = ModelPicker.modelRows(
            "", PickerTab.Agent("opencode"), listOf(agent("opencode")),
            AgentCatalog(models = mapOf("opencode" to listOf(m("x", "GLM"), m("y", "GLM"), m("z")))), emptyList(),
        )
        assertEquals(setOf("GLM"), ModelPicker.ambiguousLabels(rows))
    }

    @Test fun fastModeInEachOfItsShapes() {
        assertEquals("on" to "off", ModelPicker.fastModeValues(opt("fastMode", listOf("off", "on"), "off")))
        assertEquals("true" to "false", ModelPicker.fastModeValues(opt("fast", listOf("false", "true"), "false")))
        assertEquals("fast" to "standard", ModelPicker.fastModeValues(opt("tier", listOf("standard", "fast"), "fast")))
        // Codex's service tier.
        assertEquals("fast" to "default", ModelPicker.fastModeValues(opt("serviceTier", listOf("default", "fast"), "default")))
        assertNull(ModelPicker.fastModeValues(opt("context", listOf("200k", "1m"), "200k")))
        val model = m("a", options = listOf(opt("tier", listOf("standard", "fast"), "standard"), opt("context", listOf("200k", "1m"), "200k")))
        val fast = ModelPicker.fastMode(model, mapOf("tier" to "fast"))!!
        assertEquals("tier", fast.optionId)
        assertTrue(fast.fast)
        assertFalse(ModelPicker.fastMode(model, emptyMap())!!.fast)
        assertEquals(listOf("context"), ModelPicker.settingOptions(model, false).map { it.id })
    }

    @Test fun onOffOptionsAreSwitchesAndUltracodeSavedAsALevelOpensAsXHighWithTheSwitchOn() {
        assertEquals("on" to "off", ModelPicker.switchValues(opt("ultracode", listOf("off", "on"), "off")))
        assertEquals("true" to "false", ModelPicker.switchValues(opt("thinking", listOf("true", "false"), "false")))
        assertNull(ModelPicker.switchValues(opt("contextWindow", listOf("200k", "1m"), "200k")))
        val claude = m("claude-opus-5-5", ladder = listOf("low", "medium", "high", "xhigh", "max", "ultrathink"), options = listOf(opt("ultracode", listOf("off", "on"), "off")))
        val withContext = m("b", options = listOf(opt("contextWindow", listOf("200k", "1m"), "200k"), opt("ultracode", listOf("off", "on"), "off"), opt("fastMode", listOf("off", "on"), "off")))
        assertEquals(listOf("contextWindow"), ModelPicker.settingOptions(withContext, false).map { it.id })
        assertEquals(listOf("ultracode"), ModelPicker.switchOptions(withContext).map { it.id })
        val legacy = config.copy(reasoning = "ultracode")
        assertEquals(legacy.copy(reasoning = "xhigh", modelOptions = mapOf("ultracode" to "on")), ModelPicker.upgradeUltracode(legacy, claude))
        assertEquals(legacy.copy(reasoning = "xhigh"), ModelPicker.upgradeUltracode(legacy, m("gpt")))
        assertEquals(mapOf("ultracode" to "off"), ModelPicker.upgradeUltracode(legacy.copy(modelOptions = mapOf("ultracode" to "off")), claude).modelOptions)
        val high = config.copy(reasoning = "high")
        assertSame(high, ModelPicker.upgradeUltracode(high, claude))
    }

    @Test fun codexsPersistentEffortIsTheLastLevelNotASwitch() {
        val astra = m("gpt-6.3-astra", ladder = listOf("high", "ultra"), options = listOf(opt("persistent", listOf("off", "on"), "off")))
        assertEquals(emptyList<Any>(), ModelPicker.switchOptions(astra))
        assertEquals(emptyList<Any>(), ModelPicker.settingOptions(astra, false))
        fun levels(choice: ModelChoice) = ModelPicker.effortLevels(astra, emptyList(), choice)
        fun picked(choice: ModelChoice) = levels(choice).filter { it.selected }.map { it.label }
        fun pick(choice: ModelChoice, label: String) = levels(choice).first { it.label == label }.pick(choice)
        val high = config.copy(reasoning = "high", modelOptions = emptyMap())
        assertEquals(listOf("High", "Ultra", "Persistent"), levels(high).map { it.label })
        assertEquals(listOf("High"), picked(high))
        val on = pick(high, "Persistent")
        assertEquals("high", on.reasoning)
        assertEquals(mapOf("persistent" to "on"), on.modelOptions)
        assertEquals(listOf("Persistent"), picked(on))
        assertEquals("Persistent", ModelPicker.chip(on, AgentCatalog(models = mapOf(on.wireHarness to listOf(astra)))).effort)
        assertEquals("Persistent", ModelPicker.chip(on, AgentCatalog.Empty).effort)
        // Any level turns it off, the one kept underneath too.
        assertEquals(mapOf("persistent" to "off"), pick(on, "High").modelOptions)
        assertEquals(listOf("Ultra"), picked(pick(on, "Ultra")))
    }

    @Test fun effortIsTheModelsLadderElseTheAgentsElseAnEffortOption() {
        val levels = ModelPicker.effortLevels(m("a", ladder = listOf("low", "medium", "high", "max")), emptyList(), config.copy(reasoning = "max"))
        assertEquals(
            listOf(Triple("Low", false, false), Triple("Medium", false, false), Triple("High", false, true), Triple("Max", true, false)),
            levels.map { Triple(it.label, it.selected, it.isDefault) },
        )
        assertEquals("low", levels[0].pick(config).reasoning)
        assertEquals("a", levels[0].pick(config).modelId)
        assertEquals(listOf("Low", "Medium"), ModelPicker.effortLevels(m("a"), listOf("low", "medium"), config).map { it.label })
        assertEquals(emptyList<Any>(), ModelPicker.effortLevels(null, listOf("low"), config))
        val effort = ModelOption("effort", "Effort", listOf(OptionChoice("l", "Light"), OptionChoice("m", "Moderate")), "m")
        val viaOption = ModelPicker.effortLevels(m("a", options = listOf(effort)), emptyList(), config)
        assertEquals(listOf(Triple("Light", false, false), Triple("Moderate", true, true)), viaOption.map { Triple(it.label, it.selected, it.isDefault) })
        assertEquals(mapOf("effort" to "l"), viaOption[0].pick(config).modelOptions)
        assertEquals(emptyList<Any>(), ModelPicker.settingOptions(m("a", options = listOf(effort)), true))
    }

    @Test fun theFullLadderReadsAsTheDesktopsWords() {
        assertEquals(
            listOf("Minimal", "Low", "Medium", "High", "X-High", "Max", "Ultrathink", "Ultracode"),
            listOf("minimal", "low", "medium", "high", "xhigh", "max", "ultrathink", "ultracode").map(ModelPicker::reasoningLabel),
        )
        assertEquals("Turbo", ModelPicker.reasoningLabel("turbo"))
        assertEquals("X-High", ModelChoice(Harness.Codex, "GPT", "xhigh").effortLabel)
    }

    @Test fun theChipShowsModelEffortAndFast() {
        val opus = DemoData.catalog.models("claude-code").first()
        val choice = ModelChoice(Harness.ClaudeCode, "?", "xhigh", "claude-code", opus.id, mapOf("fastMode" to "on"))
        val chip = ModelPicker.chip(choice, DemoData.catalog)
        assertEquals("Opus 5.5", chip.model)
        assertEquals("X-High", chip.effort)
        assertTrue(chip.fast)
        // A legacy ultracode level reads as X-High.
        assertEquals("X-High", ModelPicker.chip(choice.copy(reasoning = "ultracode", modelOptions = emptyMap()), DemoData.catalog).effort)
        assertFalse(ModelPicker.chip(choice.copy(modelOptions = emptyMap()), DemoData.catalog).fast)
        // Codex's tier, and no catalog at all.
        val codex = ModelChoice(Harness.Codex, "GPT-5.5", "medium", "codex", "gpt-5.5", mapOf("serviceTier" to "fast"))
        assertTrue(ModelPicker.chip(codex, DemoData.catalog).fast)
        assertTrue(ModelPicker.chip(codex, AgentCatalog.Empty).fast)
        assertEquals("GPT-5.5", ModelPicker.chip(codex, AgentCatalog.Empty).model)
    }

    @Test fun listModelsRowsDecodeWithTheirOptions() {
        val row = parseJson(
            """{"id":"claude-opus-5-5","label":"Opus 5.5","description":"Most capable","reasoningLevels":["low","high"],
               "options":[{"id":"contextWindow","label":"Context window","choices":[{"id":"200k","label":"200K"},{"id":"1m","label":"1M"}],"defaultChoice":"200k"}]}""",
        ) as JsonObject
        val model = AgentCatalog.model(row)!!
        assertEquals("Opus 5.5", model.label)
        assertEquals(listOf("low", "high"), model.reasoningLevels)
        assertEquals("200k", model.options.single().defaultChoice)
        assertEquals(listOf("200K", "1M"), model.options.single().choices.map { it.label })
    }

    @Test fun catalogsMergeAgentsAndModelsOnce() {
        val a = AgentCatalog(listOf(agent("claude-code")), mapOf("claude-code" to listOf(m("x"))))
        val b = AgentCatalog(listOf(agent("claude-code"), agent("codex")), mapOf("claude-code" to listOf(m("x"), m("y")), "codex" to listOf(m("z"))))
        val merged = a + b
        assertEquals(listOf("claude-code", "codex"), merged.agents.map { it.id })
        assertEquals(listOf("x", "y"), merged.models("claude-code").map { it.id })
    }

    @Test fun aChatsConfigKeepsItsOptionsForTheNextRun() {
        val config = WireChatConfig.decode(
            parseJson("""{"harness":"claude-code","model":"claude-opus-5-5","reasoning":"xhigh","sandbox":"workspace-write","modelOptions":{"fastMode":"on","ultracode":"on","n":3}}""") as JsonObject,
        )
        assertEquals(mapOf("fastMode" to "on", "ultracode" to "on"), config.modelOptions)
        assertEquals("xhigh", config.reasoning)
    }
}

/** Attachments and the "/" list: the web's view.ts and logic.ts rules. */
class ComposerLogicTests {
    @Test fun anyTypeOfFileGoesUpToTheEngines32MiB() {
        assertNull(Attachments.problem("a.png", 10))
        assertNull(Attachments.problem("fits.zip", Attachments.MAX_BYTES - 2))
        // The engine rounds up to whole base64 groups: one byte under the cap is refused there.
        assertEquals("Couldn’t attach big.zip because it’s larger than 32 MB.", Attachments.problem("big.zip", Attachments.MAX_BYTES - 1))
        assertEquals("Couldn’t attach big.png because it’s larger than 32 MB.", Attachments.problem("big.png", Attachments.MAX_BYTES + 1))
        assertEquals("Couldn’t attach a.txt because it’s empty.", Attachments.problem("a.txt", 0))
        assertEquals("Couldn’t attach that file because it’s empty.", Attachments.problem(null, 0))
        assertEquals(12, Attachments.MAX_COUNT)
    }

    @Test fun namesFollowTheFileOrBecomeImageN() {
        assertEquals("image-1.jpg", Attachments.name(null, "image/jpeg", 0))
        assertEquals("image-3.png", Attachments.name("", "image/png", 2))
        assertEquals("shot.png", Attachments.name("shot.png", "image/png", 0))
        assertEquals("IMG_0001.jpeg", Attachments.name("IMG_0001.jpeg", "image/jpeg", 0))
        // A HEIC photo made a JPEG.
        assertEquals("IMG_0002.jpg", Attachments.name("IMG_0002.HEIC", "image/jpeg", 0))
        assertEquals("spec.pdf", Attachments.name("spec.pdf", "application/pdf", 0))
        assertEquals("file-2.json", Attachments.name(null, "application/json", 1))
        assertEquals("file-1", Attachments.name(null, "application/x-unknown", 0))
    }

    @Test fun heicBecomesJpegAndReadableTypesStay() {
        assertTrue(Attachments.needsJpeg("image/heic", "a.heic"))
        assertTrue(Attachments.needsJpeg("image/heif", null))
        assertTrue(Attachments.needsJpeg("application/octet-stream", "photo.HEIC"))
        for (type in listOf("image/png", "image/jpeg", "image/gif", "image/webp")) assertFalse(type, Attachments.needsJpeg(type, null))
        assertFalse(Attachments.needsJpeg("application/pdf", "a.pdf"))
    }

    @Test fun theTrailerIsTheDesktopsExactly() {
        assertEquals("hi", Attachments.withAttachments("hi", emptyList()))
        assertEquals(
            "Look\n\nAttached images (local files — open them to view):\n- /tmp/a.png\n- /tmp/b.pdf",
            Attachments.withAttachments("Look", listOf("/tmp/a.png", "/tmp/b.pdf")),
        )
        assertEquals("See the attached image(s).\n\nAttached images (local files — open them to view):\n- /a.jpg", Attachments.withAttachments("  ", listOf("/a.jpg")))
        assertEquals("See the attached file(s).", Attachments.placeholder(listOf("/a.jpg", "/b.log")))
        val split = Attachments.split(Attachments.withAttachments("Look", listOf("/tmp/a.png", "/tmp/b.pdf")))
        assertEquals("Look", split.text)
        assertEquals(listOf("/tmp/a.png", "/tmp/b.pdf"), split.paths)
        // Not a trailer: left alone.
        assertEquals(Attachments.Split("Attached images (local files — open them to view):\n- x", emptyList()), Attachments.split("Attached images (local files — open them to view):\n- x"))
        assertEquals(emptyList<String>(), Attachments.split("a\n\nAttached images (local files — open them to view):\nnot a path").paths)
    }

    @Test fun chunksAre510000BytesUnderTheRelaysMessageLimit() {
        assertEquals(510_000, Attachments.CHUNK_BYTES)
        // 680 000 base64 characters plus the envelope stays under 1 MiB.
        assertTrue((Attachments.CHUNK_BYTES / 3) * 4 + 1_024 < 1_048_576)
        assertEquals(listOf(0 until 0), Attachments.chunks(0))
        assertEquals(listOf(0 until 10), Attachments.chunks(10))
        assertEquals(listOf(0 until 510_000, 510_000 until 1_020_000, 1_020_000 until 1_020_001), Attachments.chunks(1_020_001))
    }

    @Test fun uploadChipsDropTheEnginesId() {
        assertEquals("shot.png", Attachments.label("/Users/me/.halterio/uploads/3f2a91c0-shot.png"))
        assertEquals("3f2a91c0-shot.png", Attachments.label("/Users/me/project/3f2a91c0-shot.png"))
        assertEquals("a.txt", Attachments.label("C:\\Users\\me\\uploads\\0123abcd-a.txt"))
    }

    @Test fun sizesReadShort() {
        assertEquals("12 bytes", Attachments.sizeLabel(12))
        assertEquals("47 KB", Attachments.sizeLabel(48_213))
        assertEquals("2.5 MB", Attachments.sizeLabel(2_621_440))
    }

    @Test fun aUserMessageShowsItsTextWithoutTheTrailerAndItsFilesAsChips() {
        val text = Attachments.withAttachments("Fix this", listOf("/u/a.png"))
        val entry = WireEntry.decode(
            parseJson(
                """{"id":"m1","role":"user","parts":[{"kind":"text","id":"p1","text":${kotlinx.serialization.json.JsonPrimitive(text)}},
                   {"kind":"image","id":"p2","path":"/u/b.jpg","name":"b.jpg","mimeType":"image/jpeg"}]}""",
            ) as JsonObject,
        )!!
        val row = LiveMapping.transcript(listOf(entry)).single() as TranscriptEntry.User
        assertEquals("Fix this", row.text)
        assertEquals(listOf("/u/a.png", "/u/b.jpg"), row.attachments)
    }

    @Test fun theSlashListOpensOnALoneLeadingToken() {
        assertEquals("", SlashCommands.query("/"))
        assertEquals("comp", SlashCommands.query("/comp"))
        assertNull(SlashCommands.query("/compact now"))
        assertNull(SlashCommands.query("say /compact"))
        assertNull(SlashCommands.query("/usr/bin"))
        assertNull(SlashCommands.query(""))
    }

    @Test fun rowsAreCommandsThenSkillsEachNameOnceFilteredByTheToken() {
        val commands = SlashCommands.decodeCommands(
            parseJson("""[{"name":"compact","description":"Summarize","inputHint":"instructions"},{"name":"review","description":"Review a PR"},{"name":"bad name"}]"""),
        )
        assertEquals(listOf("compact", "review"), commands.map { it.name })
        assertEquals("instructions", commands[0].inputHint)
        val skills = SlashCommands.decodeSkills(
            parseJson(
                """[{"name":"deploy","path":"/s","description":"Ship it","enabled":true,"command":{"name":"deploy","harness":"claude-code"}},
                   {"name":"nocmd","path":"/s","description":"","enabled":true},
                   {"name":"off","path":"/s","description":"","enabled":false,"command":{"name":"off","harness":"claude-code"}},
                   {"name":"dup","path":"/s","description":"","enabled":true,"command":{"name":"review","harness":"claude-code"}}]""",
            ),
        )
        assertEquals(listOf("deploy", "review"), skills.map { it.name })
        val rows = SlashCommands.rows(commands, skills)
        assertEquals(listOf("compact", "review", "deploy"), rows.map { it.name })
        assertFalse(rows[1].isSkill)
        assertEquals(listOf("review"), SlashCommands.filter(rows, "rev").map { it.name })
        assertEquals(listOf("compact", "review", "deploy"), SlashCommands.filter(rows, "").map { it.name })
    }

    @Test fun tappingARowCompletesTheToken() {
        val row = SlashRow("compact", "", null)
        assertEquals("/compact ", SlashCommands.apply("/com", row))
        assertEquals("/compact ", SlashCommands.apply("/", row))
        assertEquals("/compact keep the plan", SlashCommands.apply("/com keep the plan", row))
    }

    @Test fun slashPlacesCacheByComputerAgentAndPlace() {
        assertTrue(SlashPlace("h", "claude-code", chatId = "c").cacheKey != SlashPlace("h", "codex", chatId = "c").cacheKey)
        assertTrue(SlashPlace("h", "claude-code", spaceId = "s").cacheKey != SlashPlace("h", "claude-code", chatId = "s").cacheKey)
    }
}

/** The demo's sends with files: what the captures show. */
@OptIn(ExperimentalCoroutinesApi::class)
class DemoAttachmentTests {
    private fun png() = DraftAttachment("f1", "shot.png", "image/png", byteArrayOf(1, 2, 3))

    @Test fun aSendWithFilesShowsTheTextAndTheFiles() = runTest {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(StandardTestDispatcher(testScheduler)))
        val thread = workspace.threads.first { it.indicator != dev.halterio.android.model.ChatIndicator.Working }
        workspace.sendWithAttachments("", thread.id, listOf(png()))
        val user = workspace.transcripts[thread.id].orEmpty().filterIsInstance<TranscriptEntry.User>().last()
        assertEquals("See the attached image(s).", user.text)
        assertEquals(1, user.attachments.size)
        assertTrue(user.attachments.single().endsWith("-shot.png"))
        // The bytes stay for the thumbnail.
        assertTrue(workspace.attachmentImages.containsKey(user.attachments.single()))
    }

    @Test fun aNewSessionWithFilesWaitsForTheUpload() = runTest {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(StandardTestDispatcher(testScheduler)))
        var last = 0f
        val staging = Staging(listOf(png())) { last = it }
        val id = workspace.createThread("studio", null, "main", false, ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high"), dev.halterio.android.model.AccessMode.AcceptEdits, "Look", staging)
        staging.done.await()
        assertEquals(1f, last)
        val user = workspace.transcripts[id].orEmpty().filterIsInstance<TranscriptEntry.User>().single()
        assertEquals("Look", user.text)
        assertEquals(1, user.attachments.size)
    }

    @Test fun theDemoOffersCommands() = runTest {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(StandardTestDispatcher(testScheduler)))
        val rows = workspace.slashCommands(SlashPlace("studio", "claude-code", chatId = "fix-auth"))
        assertTrue(rows.any { it.name == "compact" })
        assertTrue(rows.any { it.isSkill })
    }
}
