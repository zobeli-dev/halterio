package dev.halterio.android.model

import kotlinx.serialization.json.Json
import kotlinx.serialization.json.JsonArray
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.JsonPrimitive
import kotlinx.serialization.json.contentOrNull

// The model picker's data and rules, ported from the web app
// (apps/web/src/ui/composer/logic.ts, apps/web/src/lib/model/view.ts) and the
// desktop panel (crates/ui/src/pickers). No Compose here: ModelPickerTests
// pins each rule.

/** One choice of a model option (`ModelOptionChoice`). */
data class OptionChoice(val id: String, val label: String)

/** A harness-specific model option (`ModelOption`): fast mode, ultracode, context window, … */
data class ModelOption(val id: String, val label: String, val choices: List<OptionChoice>, val defaultChoice: String) {
    fun has(choice: String): Boolean = choices.any { it.id == choice }
}

/** One entry of an agent's model list (`ListModels`). */
data class CatalogModel(
    val id: String,
    val label: String,
    val description: String? = null,
    val reasoningLevels: List<String> = emptyList(),
    val options: List<ModelOption> = emptyList(),
)

/** An agent as `ListHarnesses` describes it. */
data class AgentInfo(
    val id: String,
    val name: String,
    val reasoningLevels: List<String> = emptyList(),
    val enabled: Boolean = true,
    val installed: Boolean = true,
    /** Holds Read only at the agent level (`enforcesSandbox`): Claude Code and Codex. */
    val enforcesSandbox: Boolean = false,
) {
    val harness: Harness get() = Harness.of(id)
}

/** What one computer offers: its agents, and each agent's models by agent id. */
data class AgentCatalog(
    val agents: List<AgentInfo> = emptyList(),
    val models: Map<String, List<CatalogModel>> = emptyMap(),
    val state: State = State.Loaded,
) {
    sealed interface State {
        data object Loading : State
        data object Loaded : State
        data class Failed(val message: String) : State
    }

    fun agent(id: String): AgentInfo? = agents.firstOrNull { it.id == id }
    fun models(agentId: String): List<CatalogModel> = models[agentId].orEmpty()

    /** Another computer's agents and models after these; an agent or model already here wins. */
    operator fun plus(other: AgentCatalog): AgentCatalog {
        val agents = agents + other.agents.filter { a -> agents.none { it.id == a.id } }
        val models = (models.keys + other.models.keys).associateWith { id ->
            val mine = models[id].orEmpty()
            mine + other.models[id].orEmpty().filter { m -> mine.none { it.id == m.id } }
        }
        val state = if (this.agents.isEmpty() && state !is State.Loaded) other.state else state
        return AgentCatalog(agents, models, state)
    }

    companion object {
        val Empty = AgentCatalog()

        /** A `ListModels` row. */
        fun model(o: JsonObject): CatalogModel? {
            val id = o.string("id") ?: return null
            return CatalogModel(
                id = id,
                label = o.string("label") ?: id,
                description = o.string("description")?.takeIf { it.isNotBlank() },
                reasoningLevels = o.strings("reasoningLevels"),
                options = (o["options"] as? JsonArray).orEmpty().mapNotNull { option ->
                    val opt = option as? JsonObject ?: return@mapNotNull null
                    val optionId = opt.string("id") ?: return@mapNotNull null
                    val choices = (opt["choices"] as? JsonArray).orEmpty().mapNotNull { c ->
                        val choice = c as? JsonObject ?: return@mapNotNull null
                        val choiceId = choice.string("id") ?: return@mapNotNull null
                        OptionChoice(choiceId, choice.string("label") ?: choiceId)
                    }
                    ModelOption(optionId, opt.string("label") ?: optionId, choices, opt.string("defaultChoice") ?: choices.firstOrNull()?.id.orEmpty())
                },
            )
        }

        private fun JsonObject.string(key: String): String? = (this[key] as? JsonPrimitive)?.takeIf { it.isString }?.contentOrNull
        private fun JsonObject.strings(key: String): List<String> =
            (this[key] as? JsonArray).orEmpty().mapNotNull { (it as? JsonPrimitive)?.takeIf { p -> p.isString }?.content }
    }
}

/** A starred model, kept by this phone (`halterio.model.favorites`, the web's shape). */
data class FavoriteModel(val harness: String, val model: String)

/** The model list's row: an agent's model. */
data class ModelRow(val harness: String, val model: CatalogModel)

/** One rung of the Reasoning list. */
data class EffortLevel(val label: String, val selected: Boolean, val isDefault: Boolean, val pick: (ModelChoice) -> ModelChoice)

/** The model's Standard/Fast switch. */
data class FastMode(val optionId: String, val on: String, val off: String, val fast: Boolean)

/** The picker's viewed tab: the stars, or one agent. */
sealed interface PickerTab {
    data object Favorites : PickerTab
    data class Agent(val id: String) : PickerTab
}

object ModelPicker {
    const val FAVORITES_KEY = "halterio.model.favorites"
    const val ULTRACODE_OPTION = "ultracode"

    /**
     * Codex's `persistent` effort. It travels as an on/off option, because apps up to 0.13.0
     * can't read a level they don't know, but it takes the level's place: the Reasoning list
     * shows it last.
     */
    const val PERSISTENT_OPTION = "persistent"
    private const val PERSISTENT_LABEL = "Persistent"

    private fun offersPersistent(model: CatalogModel?): Boolean =
        model?.options.orEmpty().any { it.id == PERSISTENT_OPTION && it.has("on") }

    private fun persistentPicked(model: CatalogModel?, selected: Map<String, String>): Boolean =
        offersPersistent(model) && selected[PERSISTENT_OPTION] == "on"

    private val REASONING_LABELS = mapOf(
        "minimal" to "Minimal", "low" to "Low", "medium" to "Medium", "high" to "High", "xhigh" to "X-High",
        "max" to "Max", "ultra" to "Ultra", "ultracode" to "Ultracode", "ultrathink" to "Ultrathink",
    )

    /** "X-High" for `xhigh`; a level this app doesn't know reads as itself, capitalized. */
    fun reasoningLabel(level: String): String =
        REASONING_LABELS[level] ?: level.replaceFirstChar { it.uppercaseChar() }

    /** pickers.rs: the remembered level when the ladder has it, else `high`, else `medium`, else the first. */
    fun defaultReasoning(ladder: List<String>, remembered: String? = null): String? = when {
        remembered != null && remembered in ladder -> remembered
        "high" in ladder -> "high"
        "medium" in ladder -> "medium"
        else -> ladder.firstOrNull()
    }

    /** Drop option selections the model doesn't offer. */
    fun resolveModelOptions(model: CatalogModel?, selected: Map<String, String>): Map<String, String> {
        val out = linkedMapOf<String, String>()
        for (option in model?.options.orEmpty()) {
            val chosen = selected[option.id] ?: continue
            if (option.has(chosen)) out[option.id] = chosen
        }
        return out
    }

    /** The model the choice means: its own, else the catalog's first when it names none. */
    fun selectedModel(models: List<CatalogModel>, choice: ModelChoice): CatalogModel? {
        if (models.isEmpty()) return null
        val id = choice.modelId ?: return models.first()
        return models.firstOrNull { it.id == id }
    }

    /** Pick a model of `agent`: keep the effort when the new ladder has it; options of the same agent carry over when the model offers them. */
    fun withModel(choice: ModelChoice, agent: String, model: CatalogModel): ModelChoice {
        val sameAgent = agent == choice.wireHarness
        return choice.copy(
            harness = Harness.of(agent),
            harnessId = agent,
            model = model.label,
            modelId = model.id,
            reasoning = defaultReasoning(model.reasoningLevels, choice.reasoning),
            modelOptions = resolveModelOptions(model, if (sameAgent) choice.modelOptions else emptyMap()),
        )
    }

    /** Switch agents: model, effort and options go back to the agent's defaults (pickers.rs `pick_harness`). */
    fun withHarness(choice: ModelChoice, agent: String): ModelChoice {
        if (agent == choice.wireHarness) return choice
        return ModelChoice(Harness.of(agent), "Default", null, harnessId = agent)
    }

    /** A model of another agent: `withHarness` then `withModel`, as the spec asks. */
    fun pick(choice: ModelChoice, agent: String, model: CatalogModel): ModelChoice = withModel(withHarness(choice, agent), agent, model)

    fun withReasoning(choice: ModelChoice, model: CatalogModel?, level: String): ModelChoice =
        choice.copy(modelId = model?.id ?: choice.modelId, model = model?.label ?: choice.model, reasoning = level)

    fun withOption(choice: ModelChoice, model: CatalogModel?, optionId: String, choiceId: String): ModelChoice = choice.copy(
        modelId = model?.id ?: choice.modelId,
        model = model?.label ?: choice.model,
        modelOptions = resolveModelOptions(model, choice.modelOptions) + (optionId to choiceId),
    )

    /** The choice an option row shows: the selection when the model offers it, else the default. */
    fun optionChoice(option: ModelOption, selected: Map<String, String>): String =
        selected[option.id]?.takeIf { option.has(it) } ?: option.defaultChoice

    /** The agents the rail offers: enabled and installed, plus the choice's own. */
    fun railAgents(agents: List<AgentInfo>, current: String): List<AgentInfo> =
        agents.filter { (it.enabled && it.installed) || it.id == current }

    // Favorites

    fun decodeFavorites(json: String?): List<FavoriteModel> = try {
        (Json.parseToJsonElement(json ?: "[]") as? JsonArray).orEmpty().mapNotNull { element ->
            val o = element as? JsonObject ?: return@mapNotNull null
            val harness = (o["harness"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return@mapNotNull null
            val model = (o["model"] as? JsonPrimitive)?.takeIf { it.isString }?.content ?: return@mapNotNull null
            FavoriteModel(harness, model)
        }
    } catch (_: Exception) {
        emptyList()
    }

    fun encodeFavorites(favorites: List<FavoriteModel>): String = JsonArray(
        favorites.map { JsonObject(mapOf("harness" to JsonPrimitive(it.harness), "model" to JsonPrimitive(it.model))) },
    ).toString()

    fun isFavorite(favorites: List<FavoriteModel>, harness: String, model: String): Boolean =
        favorites.any { it.harness == harness && it.model == model }

    fun toggleFavorite(favorites: List<FavoriteModel>, harness: String, model: String): List<FavoriteModel> =
        if (isFavorite(favorites, harness, model)) favorites.filterNot { it.harness == harness && it.model == model }
        else favorites + FavoriteModel(harness, model)

    // The model list

    /**
     * The rows the picker lists (pickers.rs `scoped_model_rows`). The query never leaves
     * the viewed tab; without one an agent's tab lists its stars first.
     */
    fun modelRows(query: String, view: PickerTab, agents: List<AgentInfo>, catalog: AgentCatalog, favorites: List<FavoriteModel>): List<ModelRow> {
        val rows = mutableListOf<ModelRow>()
        for (agent in agents) {
            if (view is PickerTab.Agent && agent.id != view.id) continue
            for (model in catalog.models(agent.id)) {
                if (view is PickerTab.Favorites && !isFavorite(favorites, agent.id, model.id)) continue
                rows += ModelRow(agent.id, model)
            }
        }
        if (query.isNotBlank()) return filterRank(query, rows) { "${it.model.label} ${it.model.description.orEmpty()} ${it.model.id}" }
        if (view is PickerTab.Favorites) return rows
        val starred = rows.filter { isFavorite(favorites, it.harness, it.model.id) }
        return starred + rows.filter { it !in starred }
    }

    /** Labels that repeat in a list: those rows show their description to tell them apart. */
    fun ambiguousLabels(rows: List<ModelRow>): Set<String> {
        val seen = mutableSetOf<String>()
        val twice = mutableSetOf<String>()
        for (row in rows) if (!seen.add(row.model.label)) twice += row.model.label
        return twice
    }

    /** Rank names for a query: prefix matches, then word starts, then anywhere, then in-order letters. */
    fun <T> filterRank(query: String, items: List<T>, name: (T) -> String): List<T> {
        val q = query.trim().lowercase()
        if (q.isEmpty()) return items
        data class Scored<T>(val item: T, val score: Int, val at: Int)
        val scored = mutableListOf<Scored<T>>()
        items.forEachIndexed { at, item ->
            val n = name(item).lowercase()
            val index = n.indexOf(q)
            val score = when {
                index == 0 -> 0
                index > 0 -> if (n[index - 1] in " \t\n-_:./") 1 else 2
                else -> {
                    var i = 0
                    for (ch in n) if (i < q.length && ch == q[i]) i++
                    if (i < q.length) return@forEachIndexed
                    3
                }
            }
            scored += Scored(item, score, at)
        }
        return scored.sortedWith(compareBy<Scored<T>>({ it.score }, { it.at })).map { it.item }
    }

    // The right column: effort, settings, fast mode, switches

    /** Model options that are really the effort ladder (compact.rs `EFFORT_OPTION_IDS`). */
    private val EFFORT_OPTION_IDS = setOf("effort", "reasoning", "reasoning_effort")

    /** A fast-mode option's on and off choices (pickers.rs `fast_mode_values`). */
    fun fastModeValues(option: ModelOption): Pair<String, String>? {
        val on = when {
            (option.id == "fastMode" || option.id == "fast_mode") && option.has("on") -> "on"
            option.id == "fast" && option.has("true") -> "true"
            option.has("fast") -> "fast"
            else -> return null
        }
        val off = if (option.defaultChoice != on && option.has(option.defaultChoice)) option.defaultChoice
        else option.choices.firstOrNull { it.id != on }?.id
        return off?.let { on to it }
    }

    fun fastMode(model: CatalogModel?, selected: Map<String, String>): FastMode? {
        for (option in model?.options.orEmpty()) {
            val (on, off) = fastModeValues(option) ?: continue
            return FastMode(option.id, on, off, optionChoice(option, selected) == on)
        }
        return null
    }

    /**
     * The Reasoning list (compact.rs `compact_effort`): the model's ladder, else its
     * agent's, else an option that is an effort ladder. Empty when the model has none.
     */
    fun effortLevels(model: CatalogModel?, agentLadder: List<String>, choice: ModelChoice): List<EffortLevel> {
        val ladder = when {
            model == null -> emptyList()
            model.reasoningLevels.isNotEmpty() -> model.reasoningLevels
            else -> agentLadder
        }
        if (ladder.isNotEmpty()) {
            val persistent = persistentPicked(model, choice.modelOptions)
            val current = if (persistent) null else defaultReasoning(ladder, choice.reasoning)
            val fallback = defaultReasoning(ladder)
            val levels = ladder.map { level ->
                EffortLevel(reasoningLabel(level), level == current, level == fallback) {
                    val off = if (persistentPicked(model, it.modelOptions)) withOption(it, model, PERSISTENT_OPTION, "off") else it
                    withReasoning(off, model, level)
                }
            }
            if (!offersPersistent(model)) return levels
            return levels + EffortLevel(PERSISTENT_LABEL, persistent, false) { withOption(it, model, PERSISTENT_OPTION, "on") }
        }
        val option = model?.options?.firstOrNull { it.id in EFFORT_OPTION_IDS && it.choices.size > 1 } ?: return emptyList()
        val current = optionChoice(option, choice.modelOptions)
        return option.choices.map { c ->
            EffortLevel(c.label, c.id == current, c.id == option.defaultChoice) { withOption(it, model, option.id, c.id) }
        }
    }

    /** Whether the Reasoning list comes from an option rather than a ladder. */
    fun effortFromOption(model: CatalogModel?, agentLadder: List<String>): Boolean =
        model != null && model.reasoningLevels.isEmpty() && agentLadder.isEmpty()

    /** An on/off option's two choices (Ultracode, Thinking), drawn as a switch. */
    fun switchValues(option: ModelOption): Pair<String, String>? {
        if (option.choices.size != 2) return null
        val ids = option.choices.map { it.id }
        for ((on, off) in listOf("on" to "off", "true" to "false")) if (on in ids && off in ids) return on to off
        return null
    }

    /** Options listed as rows (Context window ›): all but the effort ladder, fast mode and the switches. */
    fun settingOptions(model: CatalogModel?, effortFromOption: Boolean): List<ModelOption> = model?.options.orEmpty().filter {
        fastModeValues(it) == null && switchValues(it) == null &&
            !(effortFromOption && it.id in EFFORT_OPTION_IDS && it.choices.size > 1)
    }

    /** The on/off options: tags at the footer's right end. */
    fun switchOptions(model: CatalogModel?): List<ModelOption> =
        model?.options.orEmpty().filter { it.id != PERSISTENT_OPTION && fastModeValues(it) == null && switchValues(it) != null }

    /**
     * A config saved at the old `ultracode` level, as the picker shows and edits it: X-High
     * with the model's ultracode switch on. Other choices pass through.
     */
    fun upgradeUltracode(choice: ModelChoice, model: CatalogModel?): ModelChoice {
        if (choice.reasoning != "ultracode") return choice
        val switchable = model?.options?.any { it.id == ULTRACODE_OPTION } == true
        return choice.copy(
            reasoning = "xhigh",
            modelOptions = if (switchable && ULTRACODE_OPTION !in choice.modelOptions) choice.modelOptions + (ULTRACODE_OPTION to "on") else choice.modelOptions,
        )
    }

    /** What the composer chip reads for a choice, with the catalog when the phone has it. */
    data class Chip(val model: String, val effort: String?, val fast: Boolean)

    fun chip(choice: ModelChoice, catalog: AgentCatalog): Chip {
        val model = selectedModel(catalog.models(choice.wireHarness), choice)
        val shown = upgradeUltracode(choice, model)
        val label = model?.label ?: choice.model
        val persistent = (model == null || offersPersistent(model)) && shown.modelOptions[PERSISTENT_OPTION] == "on"
        val effort = PERSISTENT_LABEL.takeIf { persistent }
            ?: shown.reasoning?.let(::reasoningLabel)
            ?: if (model != null) effortLevels(model, catalog.agent(choice.wireHarness)?.reasoningLevels.orEmpty(), shown).firstOrNull { it.selected }?.label else null
        // Without the model's options (a computer not loaded yet): the usual fast values.
        val fast = model?.let { fastMode(it, shown.modelOptions)?.fast } ?: shown.modelOptions.any { (k, v) ->
            ((k == "fastMode" || k == "fast_mode") && v == "on") || (k == "fast" && v == "true") || v == "fast"
        }
        return Chip(label, effort, fast)
    }

    /** JSON values of a chat's `modelOptions`, as the picker's strings (non-string values are dropped, as the web does). */
    fun stringOptions(o: JsonObject?): Map<String, String> =
        o?.entries?.mapNotNull { (k, v) -> (v as? JsonPrimitive)?.takeIf { it.isString }?.let { k to it.content } }?.toMap().orEmpty()
}
