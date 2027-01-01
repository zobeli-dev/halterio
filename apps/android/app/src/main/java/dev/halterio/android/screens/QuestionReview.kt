package dev.halterio.android.screens

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.relocation.BringIntoViewRequester
import androidx.compose.foundation.relocation.bringIntoViewRequester
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.selection.toggleable
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CheckboxDefaults
import androidx.compose.material3.RadioButton
import androidx.compose.material3.RadioButtonDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.Palette
import dev.halterio.android.design.PickerFooter
import dev.halterio.android.design.PickerHeader
import dev.halterio.android.design.PickerLeading
import dev.halterio.android.design.PickerScreen
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.PendingRequest
import dev.halterio.android.model.RequestAnswer
import dev.halterio.android.model.RequestQuestion
import dev.halterio.android.model.Workspace

/** One draft per question. A typed override never destroys the picks underneath it. */
private class AnswerDraft(text: String, picks: List<Int> = emptyList()) {
    var text by mutableStateOf(text)
    var picks by mutableStateOf(picks)

    fun pick(index: Int, multiple: Boolean) {
        picks = when {
            !multiple -> listOf(index)
            index in picks -> picks - index
            else -> picks + index
        }
    }

    fun answer(question: RequestQuestion): RequestAnswer? {
        val typed = if (question.multiline) text else text.trim()
        val labels = when {
            typed.isNotEmpty() || (question.multiline && question.options.isEmpty()) -> listOf(typed)
            picks.isNotEmpty() -> picks.map { question.options[it] }
            else -> return null
        }
        return RequestAnswer(question.id, labels)
    }

    companion object {
        val saver = listSaver<AnswerDraft, Any>(
            save = { listOf(it.text, it.picks.toIntArray()) },
            restore = { AnswerDraft(it[0] as String, (it[1] as IntArray).toList()) },
        )
    }
}

/** Simple options still answer in the dock. Rich questions have a separate, request-scoped editor. */
@Composable
internal fun QuestionRequest(
    request: PendingRequest,
    online: Boolean,
    submitting: Boolean,
    error: String?,
    respond: (Workspace.Decision) -> Unit,
) {
    val questions = request.questions
    val first = questions.firstOrNull() ?: return
    var reviewing by rememberSaveable { mutableStateOf(false) }
    val drafts = questions.mapIndexed { index, question ->
        key(index, question.id) {
            rememberSaveable(question, saver = AnswerDraft.saver) { AnswerDraft(question.prefill.orEmpty()) }
        }
    }
    Text(
        first.prompt, style = ui(15f), color = Palette.text,
        maxLines = if (request.needsReview) 3 else Int.MAX_VALUE, overflow = TextOverflow.Ellipsis,
    )
    if (!reviewing) RequestStatus(online, submitting, error, question = true)
    if (!request.needsReview) {
        for (option in first.options) {
            CapsuleButton(
                option, { respond(Workspace.Decision.Answer(option)) }, enabled = online && !submitting,
                height = 40.dp, expand = true, multiline = true,
            )
        }
    }
    CapsuleButton(
        if (request.needsReview) "Review and answer" else "Write an answer", { reviewing = true },
        kind = if (request.needsReview) ButtonKind.Primary else ButtonKind.Ghost,
        height = 40.dp, expand = true, multiline = true,
    )
    if (reviewing) {
        // The picker supplies a full page on a phone and a bounded dialog on a
        // tablet. Both keep the actions above the keyboard. Only acceptance
        // removes the request, so an error keeps the same page and answers.
        PickerScreen(onDismiss = { reviewing = false }) {
            val focus = LocalFocusManager.current
            var page by rememberSaveable(questions) { mutableIntStateOf(0) }
            val last = page == questions.lastIndex
            val current = questions[page]
            val draft = drafts[page]
            fun move(to: Int) {
                focus.clearFocus()
                page = to
            }
            BackHandler(enabled = page > 0) { move(page - 1) }
            Column(Modifier.fillMaxSize()) {
                PickerHeader(
                    "Answer", leading = PickerLeading.Close,
                    subtitle = if (questions.size > 1) "Question ${page + 1} of ${questions.size}" else "${request.harness.displayName} asks",
                )
                key(page) {
                    BoxWithConstraints(Modifier.fillMaxWidth().weight(1f)) {
                        QuestionPage(current, draft, enabled = !submitting, failed = last && error != null, compact = maxHeight < 400.dp)
                    }
                }
                PickerFooter {
                    val missing = questions.indices.firstOrNull { drafts[it].answer(questions[it]) == null }
                    if (!online || submitting || error != null) {
                        Column(Modifier.heightIn(max = 90.dp).verticalScroll(rememberScrollState())) {
                            RequestStatus(online, submitting, error, question = true)
                        }
                    } else if (last && missing != null && missing != page) {
                        Text("Answer question ${missing + 1} before submitting.", style = ui(13f), color = Palette.muted)
                    }
                    Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                        if (page > 0) {
                            CapsuleButton(
                                "Back", { move(page - 1) }, Modifier.weight(1f),
                                height = 44.dp, expand = true, multiline = true,
                            )
                        }
                        CapsuleButton(
                            if (last) "Submit" else "Next",
                            onClick = answer@{
                                if (last) {
                                    val answers = questions.mapIndexed { index, question -> drafts[index].answer(question) ?: return@answer }
                                    focus.clearFocus()
                                    respond(Workspace.Decision.Answers(answers))
                                } else move(page + 1)
                            },
                            modifier = Modifier.weight(1f), kind = ButtonKind.Primary, height = 44.dp, expand = true, multiline = true,
                            enabled = !submitting && if (last) online && missing == null else !online || draft.answer(current) != null,
                        )
                    }
                }
            }
        }
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun QuestionPage(question: RequestQuestion, draft: AnswerDraft, enabled: Boolean, failed: Boolean, compact: Boolean) {
    val shape = RoundedCornerShape(14.dp)
    // The IME and failure banner can leave a short page even in a tablet
    // dialog. Tighten vertical gaps before asking the user to scroll.
    val inset = if (compact) 10.dp else 18.dp
    val controlInset = if (compact) 10.dp else 14.dp
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 18.dp).padding(top = inset),
        verticalArrangement = Arrangement.spacedBy(if (compact) 8.dp else 12.dp),
    ) {
        Text(question.prompt, style = ui(18f, FontWeight.SemiBold), color = Palette.text, modifier = Modifier.semantics { heading() })
        if (question.multiSelect) {
            Text("Select one or more options.", style = ui(14f), color = Palette.muted)
        }
        if (question.options.isNotEmpty()) {
            Column(
                if (question.multiSelect) Modifier else Modifier.selectableGroup(),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                question.options.forEachIndexed { index, label ->
                    val picked = index in draft.picks
                    val select = { draft.pick(index, question.multiSelect) }
                    val action = if (question.multiSelect) {
                        Modifier.toggleable(picked, enabled, Role.Checkbox) { select() }
                    } else {
                        Modifier.selectable(picked, enabled, Role.RadioButton, select)
                    }
                    Row(
                        Modifier.fillMaxWidth().heightIn(min = 52.dp).clip(shape)
                            .background(if (picked) Palette.requestFill else Palette.selected)
                            .border(1.dp, if (picked) Palette.accent else Palette.hairline, shape)
                            .then(action).padding(horizontal = 14.dp, vertical = controlInset),
                        horizontalArrangement = Arrangement.spacedBy(10.dp), verticalAlignment = Alignment.CenterVertically,
                    ) {
                        if (question.multiSelect) {
                            Checkbox(
                                picked, null, enabled = enabled,
                                colors = CheckboxDefaults.colors(checkedColor = Palette.accent, uncheckedColor = Palette.muted, checkmarkColor = Palette.onAccent),
                            )
                        } else {
                            RadioButton(
                                picked, null, enabled = enabled,
                                colors = RadioButtonDefaults.colors(selectedColor = Palette.accent, unselectedColor = Palette.muted),
                            )
                        }
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(4.dp)) {
                            Text(label, style = ui(15.5f, FontWeight.Medium), color = Palette.text)
                            question.optionDetails.getOrNull(index)?.description?.takeIf { it.isNotBlank() }?.let {
                                Text(it, style = ui(14f), color = Palette.muted)
                            }
                        }
                    }
                }
            }
        }
        // As on desktop, show the most recent picked preview, or the first available plan.
        fun hasPreview(index: Int) = !question.optionDetails.getOrNull(index)?.preview.isNullOrBlank()
        val preview = draft.picks.lastOrNull(::hasPreview) ?: question.options.indices.firstOrNull(::hasPreview)
        if (preview != null) {
            Text("Preview · ${question.options[preview]}", style = ui(14f, FontWeight.SemiBold), color = Palette.muted)
            SelectionContainer {
                Text(
                    question.optionDetails[preview].preview.orEmpty(), style = uiMono(13f), color = Palette.text,
                    modifier = Modifier.fillMaxWidth().background(Palette.codeBlock, shape).padding(14.dp),
                )
            }
        }
        val overrides = draft.picks.isNotEmpty() &&
            (if (question.multiline) draft.text.isNotEmpty() else draft.text.isNotBlank())
        val fieldTitle = when {
            !overrides -> "Your answer"
            draft.picks.size == 1 -> "Your text replaces the selected option."
            else -> "Your text replaces the selected options."
        }
        Text(fieldTitle, style = ui(14f, FontWeight.SemiBold), color = Palette.muted)
        val allowsEmpty = question.multiline && question.options.isEmpty()
        val focus = LocalFocusManager.current
        val answer = remember { BringIntoViewRequester() }
        // The retry message takes room from the page just as the editor
        // loses focus. Keep a written answer visible above the new footer.
        LaunchedEffect(failed) {
            if (failed && draft.text.isNotEmpty()) answer.bringIntoView()
        }
        BasicTextField(
            draft.text, { draft.text = it }, enabled = enabled, minLines = if (question.multiline) 4 else 1, maxLines = 8,
            textStyle = ui(16f).copy(color = Palette.text), cursorBrush = SolidColor(Palette.accent),
            keyboardOptions = KeyboardOptions(imeAction = if (question.multiline) ImeAction.Default else ImeAction.Done),
            keyboardActions = KeyboardActions(onDone = { focus.clearFocus() }),
            decorationBox = { input ->
                Box(contentAlignment = Alignment.CenterStart) {
                    if (draft.text.isEmpty()) {
                        Text(
                            if (question.options.isEmpty()) "Type your answer…" else "Or type your answer…",
                            style = ui(16f), color = Palette.faint, modifier = Modifier.clearAndSetSemantics {},
                        )
                    }
                    input()
                }
            },
            modifier = Modifier.fillMaxWidth().bringIntoViewRequester(answer).padding(bottom = if (allowsEmpty) 0.dp else inset)
                .heightIn(min = 48.dp).background(Palette.input, shape).border(1.dp, Palette.edge, shape)
                .padding(horizontal = 14.dp, vertical = controlInset).semantics { contentDescription = "Your answer" },
        )
        if (allowsEmpty) {
            Text("An empty answer is allowed.", style = ui(13f), color = Palette.muted, modifier = Modifier.padding(bottom = inset))
        }
    }
}
