package dev.halterio.android.design

import androidx.activity.compose.BackHandler
import androidx.compose.animation.AnimatedContent
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.animation.core.MutableTransitionState
import androidx.compose.animation.core.tween
import androidx.compose.animation.fadeIn
import androidx.compose.animation.fadeOut
import androidx.compose.animation.slideInHorizontally
import androidx.compose.animation.slideInVertically
import androidx.compose.animation.slideOutHorizontally
import androidx.compose.animation.slideOutVertically
import androidx.compose.animation.togetherWith
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.gestures.animateScrollBy
import androidx.compose.foundation.gestures.scrollBy
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import android.os.Build
import android.view.WindowManager
import androidx.compose.foundation.layout.BoxWithConstraints
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.systemBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Search
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.saveable.rememberSaveableStateHolder
import androidx.compose.runtime.compositionLocalOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.selected
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.rememberTextMeasurer
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.window.DialogWindowProvider
import dev.halterio.android.app.Adaptive

// A choice that needs room (the model, the project, adding a project) gets a
// screen of its own instead of a menu: the whole screen on a phone, a centred
// dialog on a tablet (docs/design/mobile-app.md §4.5b; the rule is
// `Adaptive.picker`). These are its frame: the presentation, the pages pushed
// inside it, the header, the search field and the rows. Port of the iOS
// `Design/PickerScreen.swift`.

/** What a picker's header button and the system's Back do here: leave a pushed page, else close the picker. */
val LocalPickerBack = compositionLocalOf<() -> Unit> { {} }

/**
 * Present [content] as a picker: a full-screen page on a phone, a dialog on a
 * tablet. Its own window, so it also covers a sheet it was opened from.
 * [content] gets `close`, which plays the way out and then calls [onDismiss].
 */
@Composable
fun PickerScreen(onDismiss: () -> Unit, content: @Composable (close: () -> Unit) -> Unit) {
    val configuration = LocalConfiguration.current
    val presentation = Adaptive.picker(configuration.screenWidthDp.toFloat(), configuration.screenHeightDp.toFloat())
    val shown = remember { MutableTransitionState(false).apply { targetState = true } }
    val dismiss by rememberUpdatedState(onDismiss)
    val close = remember(shown) { { shown.targetState = false } }
    LaunchedEffect(shown.isIdle, shown.currentState) {
        if (shown.isIdle && !shown.currentState && !shown.targetState) dismiss()
    }
    Dialog(close, DialogProperties(usePlatformDefaultWidth = false, decorFitsSystemWindows = false)) {
        // The page slides in by itself; the window's own fade would show through it.
        val window = (LocalView.current.parent as? DialogWindowProvider)?.window
        DisposableEffect(window, presentation) {
            window?.run {
                setWindowAnimations(0)
                if (presentation is Adaptive.Picker.Page) setDimAmount(0f)
                // A dialog's window is as large as what it holds and stops at the status bar
                // and the camera's cutout: this one is the whole screen, bars included.
                setLayout(WindowManager.LayoutParams.MATCH_PARENT, WindowManager.LayoutParams.MATCH_PARENT)
                addFlags(WindowManager.LayoutParams.FLAG_LAYOUT_IN_SCREEN or WindowManager.LayoutParams.FLAG_LAYOUT_INSET_DECOR)
                attributes = attributes.apply {
                    if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                        // The page pads itself for the bars (`systemBarsPadding`).
                        fitInsetsTypes = 0
                        layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
                    } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
                        layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
                    }
                }
            }
            onDispose {}
        }
        CompositionLocalProvider(LocalPickerBack provides close) {
            when (presentation) {
                Adaptive.Picker.Page -> AnimatedVisibility(
                    shown, enter = slideInVertically(tween(260)) { it }, exit = slideOutVertically(tween(220)) { it },
                ) {
                    Box(Modifier.fillMaxSize().background(Palette.panel).systemBarsPadding().imePadding()) { content(close) }
                }
                is Adaptive.Picker.Dialog -> Box(
                    // Inside taps are consumed by the card below. A clickable
                    // ancestor would merge its text into a full-screen button.
                    Modifier.fillMaxSize().pointerInput(close) { detectTapGestures { close() } }
                        .systemBarsPadding().imePadding().padding(Adaptive.PICKER_MARGIN_DP.dp),
                    contentAlignment = Alignment.Center,
                ) {
                    val shape = RoundedCornerShape(Metrics.sheetRadius)
                    AnimatedVisibility(
                        shown, enter = fadeIn(tween(160)) + slideInVertically(tween(220)) { it / 12 },
                        exit = fadeOut(tween(140)) + slideOutVertically(tween(180)) { it / 12 },
                    ) {
                        Box(
                            Modifier.widthIn(max = Adaptive.PICKER_WIDTH_DP.dp).heightIn(max = Adaptive.PICKER_HEIGHT_DP.dp).fillMaxSize()
                                .clip(shape).background(Palette.panel).border(1.dp, Palette.edge, shape)
                                .pointerInput(Unit) { detectTapGestures { } },
                        ) { content(close) }
                    }
                }
            }
        }
    }
}

/**
 * The pages of a picker: [root] with [pages] pushed over it, the last on
 * screen. Back (the system's and the header's) leaves a pushed page through
 * [onPages]; on the first page it closes the picker.
 */
@Composable
fun <R> PickerPages(pages: List<R>, onPages: (List<R>) -> Unit, root: @Composable () -> Unit, page: @Composable (R) -> Unit) {
    val close = LocalPickerBack.current
    val back = { Adaptive.pickerBack(pages)?.let(onPages) ?: close() }
    BackHandler(enabled = pages.isNotEmpty(), onBack = back)
    // A page under a pushed one keeps what was typed in it (`rememberSaveable`), until it is popped.
    val holder = rememberSaveableStateHolder()
    fun key(stack: List<R>) = if (stack.isEmpty()) "0" else "${stack.size}/${stack.last()}"
    val live = pages.indices.map { key(pages.take(it + 1)) }.toSet() + "0"
    val saved = remember(holder) { mutableSetOf<String>() }
    SideEffect {
        for (gone in saved - live) holder.removeState(gone)
        saved.clear()
        saved += live
    }
    AnimatedContent(
        targetState = pages,
        transitionSpec = {
            if (targetState.size >= initialState.size) {
                slideInHorizontally(tween(260)) { it } togetherWith slideOutHorizontally(tween(260)) { -it / 4 }
            } else {
                slideInHorizontally(tween(260)) { -it / 4 } togetherWith slideOutHorizontally(tween(260)) { it }
            }
        },
        // A page keeps its state while another is pushed over it or it changes only below.
        contentKey = { it.size to it.lastOrNull() },
        label = "picker",
    ) { shown ->
        CompositionLocalProvider(LocalPickerBack provides back) {
            holder.SaveableStateProvider(key(shown)) {
                Box(Modifier.fillMaxSize().background(Palette.panel)) {
                    val top = shown.lastOrNull()
                    if (top == null) root() else page(top)
                }
            }
        }
    }
}

/** A round, flat button for a picker's header: on the panel a glass one would disappear. */
@Composable
fun PickerIconButton(icon: ImageVector, label: String, onClick: () -> Unit) {
    Box(
        Modifier.size(Metrics.minTarget).clip(CircleShape).clickable(role = Role.Button, onClickLabel = label, onClick = onClick)
            .semantics { contentDescription = label },
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(34.dp).background(Color.White.copy(alpha = 0.08f), CircleShape), contentAlignment = Alignment.Center) {
            Icon(icon, null, tint = Palette.text, modifier = Modifier.size(18.dp))
        }
    }
}

enum class PickerLeading { Close, Back }

/**
 * Close (the picker's first page) or back (a page pushed in it), the title
 * with what it is about under it, and the page's own actions.
 */
@Composable
fun PickerHeader(
    title: String,
    subtitle: String? = null,
    leading: PickerLeading = PickerLeading.Back,
    trailing: @Composable RowScope.() -> Unit = {},
) {
    val back = LocalPickerBack.current
    Column(Modifier.fillMaxWidth().background(Palette.panel)) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            modifier = Modifier.fillMaxWidth().padding(start = 8.dp, end = 8.dp, top = 8.dp, bottom = 8.dp),
        ) {
            when (leading) {
                PickerLeading.Close -> PickerIconButton(Icons.Rounded.Close, "Close", back)
                PickerLeading.Back -> PickerIconButton(Icons.Rounded.ChevronLeft, "Back", back)
            }
            Column(Modifier.weight(1f).semantics(mergeDescendants = true) { heading() }, verticalArrangement = Arrangement.spacedBy(1.dp)) {
                Text(title, style = ui(17f, FontWeight.SemiBold), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
                if (subtitle != null) StartEllipsisText(subtitle, ui(12.5f), Palette.faint)
            }
            Row(content = trailing)
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(Palette.hairline))
    }
}

/** One line, cut at its start when it doesn't fit: a path's end is what tells folders apart. */
@Composable
fun StartEllipsisText(text: String, style: TextStyle, color: Color, modifier: Modifier = Modifier) {
    val measurer = rememberTextMeasurer()
    BoxWithConstraints(modifier) {
        val width = constraints.maxWidth
        val shown = remember(text, style, width) {
            fun fits(candidate: String) = measurer.measure(candidate, style, maxLines = 1, softWrap = false).size.width <= width
            if (!constraints.hasBoundedWidth || fits(text)) {
                text
            } else {
                // The longest end of the text that fits after "…".
                var low = 1
                var high = text.length
                while (low < high) {
                    val middle = (low + high) / 2
                    if (fits("…" + text.substring(middle))) high = middle else low = middle + 1
                }
                "…" + text.substring(low)
            }
        }
        Text(shown, style = style, color = color, maxLines = 1, softWrap = false, overflow = TextOverflow.Clip)
    }
}

/** The picker's search field: the input plate with a magnifier and a clear. */
@Composable
fun PickerSearchField(
    prompt: String,
    text: String,
    onChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    icon: ImageVector = Icons.Rounded.Search,
) {
    val focus = remember { FocusRequester() }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = modifier.fillMaxWidth().background(Palette.input, RoundedCornerShape(12.dp))
            .padding(start = 12.dp, end = if (text.isEmpty()) 12.dp else 0.dp),
    ) {
        Icon(icon, null, tint = Palette.faint, modifier = Modifier.size(17.dp))
        BasicTextField(
            text, onChange, singleLine = true, textStyle = ui(15.5f).copy(color = Palette.text), cursorBrush = SolidColor(Palette.accent),
            keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false),
            modifier = Modifier.weight(1f).focusRequester(focus).semantics { contentDescription = prompt },
            decorationBox = { field ->
                Box(Modifier.heightIn(min = Metrics.touchTarget), contentAlignment = Alignment.CenterStart) {
                    if (text.isEmpty()) Text(
                        prompt, style = ui(15.5f), color = Palette.faint, maxLines = 1,
                        overflow = TextOverflow.Ellipsis, modifier = Modifier.clearAndSetSemantics {},
                    )
                    field()
                }
            },
        )
        if (text.isNotEmpty()) {
            Box(
                Modifier.size(Metrics.touchTarget).clip(CircleShape).clickable(role = Role.Button) {
                    onChange("")
                    focus.requestFocus()
                },
                contentAlignment = Alignment.Center,
            ) { Icon(Icons.Rounded.Cancel, "Clear", tint = Palette.faint, modifier = Modifier.size(17.dp)) }
        }
    }
}

/** A small heading over a picker's group of rows. */
@Composable
fun PickerLabel(text: String, modifier: Modifier = Modifier) {
    Text(
        text, style = ui(12.5f, FontWeight.Medium), color = Palette.faint,
        modifier = modifier.fillMaxWidth().padding(start = 10.dp, end = 10.dp, top = 14.dp, bottom = 4.dp).semantics { heading() },
    )
}

/** The 32 dp tile a picker row starts with. */
@Composable
fun PickerSymbol(icon: ImageVector, tint: Color = Palette.muted) {
    Box(Modifier.size(32.dp).background(Color.White.copy(alpha = 0.07f), RoundedCornerShape(9.dp)), contentAlignment = Alignment.Center) {
        Icon(icon, null, tint = tint, modifier = Modifier.size(17.dp))
    }
}

enum class PickerAccessory { None, Check, Chevron }

/**
 * One row of a picker: a tile, a title with a quieter line under it, and
 * either a check (the choice made) or a chevron (it opens something).
 */
@Composable
fun PickerRow(
    title: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    detail: String? = null,
    /** The detail is a path: monospaced, cut at its start. */
    path: Boolean = false,
    selected: Boolean = false,
    accessory: PickerAccessory = PickerAccessory.None,
    enabled: Boolean = true,
    /** What a screen reader says the tap does, when the title alone doesn't. */
    label: String? = null,
    icon: @Composable () -> Unit,
) {
    val shape = RoundedCornerShape(12.dp)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = modifier.fillMaxWidth().heightIn(min = 52.dp).clip(shape)
            .background(if (selected) Palette.selected else Color.Transparent)
            .semantics {
                // Only the chosen row says so: a row that opens a page isn't "not selected".
                if (selected) this.selected = true
                if (detail != null) stateDescription = detail
            }
            .clickable(enabled = enabled, role = Role.Button, onClickLabel = label, onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 6.dp),
    ) {
        icon()
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = ui(15.5f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail != null) {
                if (path) {
                    StartEllipsisText(detail, uiMono(11.5f), Palette.faint, Modifier.fillMaxWidth())
                } else {
                    Text(detail, style = ui(12.5f), color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
        when (accessory) {
            PickerAccessory.None -> Unit
            PickerAccessory.Check -> if (selected) Icon(Icons.Rounded.Check, null, tint = Palette.accent, modifier = Modifier.size(18.dp))
            PickerAccessory.Chevron -> Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
        }
    }
}

/**
 * A choice among a few places (computers, where a project goes): capsules in
 * a row that scrolls when they don't fit.
 */
@Composable
fun <T> PickerChips(
    items: List<T>,
    selected: (T) -> Boolean,
    title: (T) -> String,
    icon: (T) -> ImageVector,
    modifier: Modifier = Modifier,
    dimmed: (T) -> Boolean = { false },
    onSelect: (T) -> Unit,
) {
    // The chosen chip is brought to the middle, so a choice past the edge isn't out of sight.
    val state = rememberLazyListState()
    val chosen = items.indexOfFirst(selected)
    var centred by remember { mutableStateOf(false) }
    LaunchedEffect(chosen, items.size) {
        if (chosen < 0) return@LaunchedEffect
        val animate = centred
        centred = true
        fun shown() = state.layoutInfo.visibleItemsInfo.firstOrNull { it.index == chosen }
        if (shown() == null) if (animate) state.animateScrollToItem(chosen) else state.scrollToItem(chosen)
        val chip = shown() ?: return@LaunchedEffect
        val info = state.layoutInfo
        val delta = chip.offset + chip.size / 2f - (info.viewportStartOffset + info.viewportEndOffset) / 2f
        if (animate) state.animateScrollBy(delta) else state.scrollBy(delta)
    }
    LazyRow(
        state = state,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        contentPadding = PaddingValues(horizontal = 12.dp),
        modifier = modifier.fillMaxWidth(),
    ) {
        items(items.size) { index ->
            val item = items[index]
            val on = selected(item)
            Box(
                Modifier.heightIn(min = Metrics.minTarget).clip(CircleShape)
                    .semantics { this.selected = on }
                    .clickable(role = Role.Tab, onClickLabel = title(item)) { onSelect(item) },
                contentAlignment = Alignment.Center,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier.height(34.dp)
                        .background(if (on) Palette.selected else Color.White.copy(alpha = 0.05f), CircleShape)
                        .then(if (on) Modifier.border(1.dp, Palette.edge, CircleShape) else Modifier)
                        .padding(horizontal = 12.dp)
                        .alpha(if (dimmed(item) && !on) 0.6f else 1f),
                ) {
                    val color = if (on) Palette.text else Palette.muted
                    Icon(icon(item), null, tint = color, modifier = Modifier.size(15.dp))
                    Text(title(item), style = ui(13.5f, FontWeight.Medium), color = color, maxLines = 1)
                }
            }
        }
    }
}

/** Loading (no [icon]), an error or nothing to show, centred in a picker page. */
@Composable
fun PickerNote(
    icon: ImageVector?,
    title: String,
    modifier: Modifier = Modifier,
    detail: String? = null,
    actions: @Composable ColumnScope.() -> Unit = {},
) {
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
        modifier = modifier.fillMaxWidth().padding(28.dp),
    ) {
        if (icon != null) {
            Icon(icon, null, tint = Palette.muted, modifier = Modifier.size(26.dp))
        } else {
            CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(22.dp))
        }
        Text(title, style = ui(16f, FontWeight.SemiBold), color = Palette.text, textAlign = TextAlign.Center)
        if (detail != null) Text(detail, style = ui(14f), color = Palette.muted, textAlign = TextAlign.Center)
        actions()
    }
}

/** A quiet sentence in a picker's list: a note under a group, "nothing here". */
@Composable
fun PickerLine(text: String, modifier: Modifier = Modifier, style: TextStyle = ui(13.5f), color: Color = Palette.faint) {
    Text(text, style = style, color = color, modifier = modifier.fillMaxWidth().padding(horizontal = 10.dp))
}

/** A picker page's bottom bar: the panel with a hairline over it, for the button that takes what is on screen. */
@Composable
fun PickerFooter(content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxWidth().background(Palette.panel)) {
        Box(Modifier.fillMaxWidth().height(1.dp).background(Palette.hairline))
        Column(Modifier.fillMaxWidth().padding(horizontal = 16.dp, vertical = 10.dp), verticalArrangement = Arrangement.spacedBy(8.dp), content = content)
    }
}
