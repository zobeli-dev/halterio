package dev.halterio.android.design

import android.graphics.BitmapFactory
import android.os.Build
import android.util.LruCache
import android.view.HapticFeedbackConstants
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.defaultMinSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.Folder
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Memory
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MenuDefaults
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.alpha
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import dev.halterio.android.model.ChatIndicator
import dev.halterio.android.model.Formatting
import dev.halterio.android.model.Harness
import dev.halterio.android.model.Project
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import java.net.HttpURLConnection
import java.net.URL

/** Line 1's status: `◌ Needs you`, `● Running`, `! Failed`, blank when idle. */
@Composable
fun StatusLabel(indicator: ChatIndicator) {
    when (indicator) {
        ChatIndicator.AwaitingInput, ChatIndicator.Completed -> {
            val done = indicator == ChatIndicator.Completed
            val color = if (done) Palette.success else Palette.needsYou
            StatusRow(if (done) "Done" else "Needs you", color) {
                if (done) {
                    Box(Modifier.size(7.dp).background(color, CircleShape))
                } else {
                    Box(
                        Modifier.size(10.dp).drawBehind {
                            drawArc(color, -90f, 270f, false, style = Stroke(1.6.dp.toPx(), cap = StrokeCap.Round))
                        },
                    )
                }
            }
        }
        ChatIndicator.Working -> StatusRow("Running", Palette.running) {
            val transition = rememberInfiniteTransition(label = "pulse")
            val pulse by transition.animateFloat(
                0f, 1f, infiniteRepeatable(tween(1400, easing = LinearEasing), RepeatMode.Restart), label = "pulse",
            )
            Box(contentAlignment = Alignment.Center) {
                Box(Modifier.size(7.dp).scale(1f + 1.4f * pulse).background(Palette.running.copy(alpha = 0.35f * (1 - pulse)), CircleShape))
                Box(Modifier.size(7.dp).background(Palette.running, CircleShape))
            }
        }
        ChatIndicator.Errored -> StatusRow("Failed", Palette.danger) {
            Text("!", style = ui(13f, FontWeight.Bold), color = Palette.danger)
        }
        ChatIndicator.Idle -> Unit
    }
}

@Composable
private fun StatusRow(title: String, color: Color, icon: @Composable () -> Unit) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
        icon()
        Text(title, style = ui(12.5f, FontWeight.SemiBold), color = color, maxLines = 1)
    }
}

/** Two-letter project monogram. */
@Composable
fun ProjectChip(project: Project, size: Dp = 20.dp) {
    val shape = RoundedCornerShape(size / 4)
    if (project.isNone) {
        Box(Modifier.size(size).background(Color.White.copy(alpha = 0.08f), shape), contentAlignment = Alignment.Center) {
            Icon(Icons.Rounded.Folder, null, tint = Palette.muted, modifier = Modifier.size(size * 0.6f))
        }
    } else {
        val (background, foreground) = ProjectPalette.pairs[ProjectPalette.index(project.id)]
        Box(Modifier.size(size).background(background, shape), contentAlignment = Alignment.Center) {
            // Scale the monogram with its tile. The project name beside it
            // follows the user's text size.
            val fontSize = with(LocalDensity.current) { (size * 0.45f).toSp() }
            Text(project.monogram, style = ui(fontSize.value, FontWeight.Bold), color = foreground, maxLines = 1)
        }
    }
}

/** The desktop's provider marks; Claude tinted, the rest monochrome. */
@Composable
fun ProviderMark(harness: Harness, size: Dp = 12.dp) {
    val tint = if (harness == Harness.ClaudeCode) Palette.claude else Palette.text
    val mark = harness.mark
    if (mark != null) {
        Icon(painterResource(mark), harness.displayName, tint = tint, modifier = Modifier.size(size))
    } else {
        Icon(Icons.Rounded.Memory, harness.displayName, tint = tint, modifier = Modifier.size(size))
    }
}

/** The 18×18 mark tile at the end of a row's third line. */
@Composable
fun ProviderBadge(harness: Harness) {
    val shape = RoundedCornerShape(4.dp)
    Box(
        Modifier.size(18.dp).background(Color.White.copy(alpha = 0.06f), shape).border(1.dp, Palette.hairline, shape),
        contentAlignment = Alignment.Center,
    ) { ProviderMark(harness, 11.dp) }
}

/** `+adds −dels`, leaving out a zero side. */
@Composable
fun DiffCounts(additions: Int, deletions: Int, style: androidx.compose.ui.text.TextStyle = Type.rowMono) {
    Row(
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        modifier = Modifier.semantics(mergeDescendants = true) { contentDescription = "$additions lines added, $deletions removed" },
    ) {
        if (additions > 0) Text("+${Formatting.compactCount(additions)}", style = style, color = Palette.success, maxLines = 1)
        if (deletions > 0) Text("−${Formatting.compactCount(deletions)}", style = style, color = Palette.danger, maxLines = 1)
    }
}

@Composable
fun SectionHeader(title: String, count: Int? = null, color: Color = Palette.muted) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 16.dp, bottom = 8.dp).semantics { heading() },
    ) {
        Text(title.uppercase(), style = Type.sectionLabel, color = color)
        if (count != null) {
            Text(
                "$count", style = ui(11f, FontWeight.SemiBold), color = Palette.text,
                modifier = Modifier.background(Color.White.copy(alpha = 0.12f), CircleShape).padding(horizontal = 7.dp, vertical = 1.dp),
            )
        }
    }
}

/** The large title on tab roots. */
@Composable
fun ScreenTitle(text: String) {
    Text(
        text, style = Type.largeTitle, color = Palette.text,
        modifier = Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 10.dp, bottom = 6.dp).semantics { heading() },
    )
}

// Buttons

enum class ButtonKind { Primary, Secondary, Ghost }

@Composable
fun CapsuleButton(
    title: String,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
    kind: ButtonKind = ButtonKind.Secondary,
    height: Dp = 34.dp,
    expand: Boolean = false,
    enabled: Boolean = true,
    icon: ImageVector? = null,
    /** A small spinner before the title, while the action runs. */
    busy: Boolean = false,
    /** Request and answer labels must remain readable at their full length. */
    multiline: Boolean = false,
) {
    val interaction = remember { MutableInteractionSource() }
    val pressed by interaction.collectIsPressedAsState()
    val (foreground, background) = when (kind) {
        ButtonKind.Primary -> if (enabled) {
            Palette.onPlate to SolidColor(if (pressed) Palette.platePressed else Palette.plate)
        } else Palette.muted to SolidColor(Palette.selected)
        ButtonKind.Secondary -> Palette.text to SolidColor(Palette.selected)
        ButtonKind.Ghost -> Palette.muted to SolidColor(Color.Transparent)
    }
    val click = Modifier.clickable(interaction, null, enabled = enabled, role = Role.Button, onClick = onClick)
    val target = if (multiline) {
        Modifier.sizeIn(minWidth = Metrics.touchTarget, minHeight = Metrics.touchTarget).then(click)
    } else Modifier.heightIn(min = Metrics.minTarget)
    Box(
        modifier.then(target).then(if (expand) Modifier.fillMaxWidth() else Modifier),
        contentAlignment = Alignment.Center,
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
            modifier = Modifier
                .then(if (expand) Modifier.fillMaxWidth() else Modifier)
                .then(if (multiline) Modifier.heightIn(min = height).clip(RoundedCornerShape(height / 2)) else Modifier.height(height).clip(CircleShape))
                .background(background)
                .then(if (multiline) Modifier else click)
                .padding(horizontal = if (kind == ButtonKind.Ghost) 8.dp else 14.dp, vertical = if (multiline) 5.dp else 0.dp)
                .alpha(when {
                    kind == ButtonKind.Primary -> 1f
                    !enabled -> 0.4f
                    pressed -> 0.75f
                    else -> 1f
                }),
        ) {
            if (busy) {
                CircularProgressIndicator(color = foreground, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
            } else if (icon != null) {
                Icon(icon, null, tint = foreground, modifier = Modifier.size(16.dp))
            }
            Text(
                title, style = ui(if (height > 40.dp) 15.5f else 13.5f, FontWeight.SemiBold), color = foreground,
                maxLines = if (multiline) Int.MAX_VALUE else 1, textAlign = if (multiline) TextAlign.Center else null,
            )
        }
    }
}

/** Round glass button in headers (search, settings, close). */
@Composable
fun GlassIconButton(
    icon: ImageVector,
    label: String,
    tint: GlassTint = GlassTint.OverArt,
    enabled: Boolean = true,
    modifier: Modifier = Modifier,
    onClick: () -> Unit,
) {
    Box(
        modifier.defaultMinSize(Metrics.minTarget, Metrics.minTarget).clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClickLabel = label, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Box(Modifier.size(34.dp).matteGlass(tint, CircleShape), contentAlignment = Alignment.Center) {
            Icon(icon, label, tint = Palette.text, modifier = Modifier.size(18.dp))
        }
    }
}

/** A glass capsule holding a label (header filters, menus). */
@Composable
fun GlassPill(modifier: Modifier = Modifier, tint: GlassTint = GlassTint.OverArt, content: @Composable RowScope.() -> Unit) {
    Box(modifier.heightIn(min = Metrics.touchTarget), contentAlignment = Alignment.Center) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
            modifier = Modifier.heightIn(min = 34.dp).matteGlass(tint, CircleShape).padding(horizontal = 12.dp),
            content = content,
        )
    }
}

@Composable
fun Chevron() {
    Icon(Icons.Rounded.KeyboardArrowDown, null, tint = Palette.muted, modifier = Modifier.size(14.dp))
}

/** A segmented control in the matte material. */
@Composable
fun <T> MatteSegmented(selection: T, options: List<T>, label: (T) -> String, modifier: Modifier = Modifier, onSelect: (T) -> Unit) {
    Row(modifier.fillMaxWidth().background(Palette.panel, CircleShape).padding(3.dp), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
        for (option in options) {
            val selected = option == selection
            Box(
                Modifier.weight(1f).heightIn(min = 34.dp).clip(CircleShape)
                    .background(if (selected) Palette.selected else Color.Transparent)
                    .clickable(role = Role.Tab) { onSelect(option) },
                contentAlignment = Alignment.Center,
            ) {
                Text(label(option), style = ui(14f, FontWeight.Medium), color = if (selected) Palette.text else Palette.muted)
            }
        }
    }
}

// Menus

@Composable
fun HalterioMenu(expanded: Boolean, onDismiss: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    DropdownMenu(
        expanded = expanded,
        onDismissRequest = onDismiss,
        containerColor = Palette.popover,
        shape = RoundedCornerShape(14.dp),
        content = content,
    )
}

@Composable
fun MenuItem(
    title: String,
    icon: ImageVector? = null,
    checked: Boolean = false,
    enabled: Boolean = true,
    destructive: Boolean = false,
    subtitle: String? = null,
    onClick: () -> Unit,
) {
    val color = if (destructive) Palette.danger else Palette.text
    DropdownMenuItem(
        text = {
            Column {
                Text(title, style = ui(15f), color = color)
                if (subtitle != null) Text(subtitle, style = ui(12.5f), color = Palette.faint)
            }
        },
        leadingIcon = icon?.let { { Icon(it, null, tint = color, modifier = Modifier.size(18.dp)) } },
        trailingIcon = if (checked) {
            { Icon(Icons.Rounded.Check, null, tint = Palette.text, modifier = Modifier.size(18.dp)) }
        } else {
            null
        },
        enabled = enabled,
        onClick = onClick,
        colors = MenuDefaults.itemColors(disabledTextColor = Palette.faint, disabledLeadingIconColor = Palette.faint),
    )
}

@Composable
fun MenuSection(title: String) {
    Text(title, style = ui(12.5f, FontWeight.Medium), color = Palette.faint, modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp))
}

@Composable
fun MenuDivider() {
    HorizontalDivider(color = Palette.hairline, modifier = Modifier.padding(vertical = 4.dp))
}

// Grouped lists (settings style: panel cards on the canvas)

@Composable
fun GroupLabel(text: String) {
    Text(text, style = ui(13f, FontWeight.Medium), color = Palette.muted, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 22.dp, bottom = 8.dp))
}

/** Rows separated by hairlines on a panel card. Each child is one row. */
@Composable
fun SettingsGroup(modifier: Modifier = Modifier, rows: List<@Composable () -> Unit>) {
    Column(modifier.padding(horizontal = 16.dp).fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(Palette.panel)) {
        rows.forEachIndexed { index, row ->
            if (index > 0) Box(Modifier.padding(start = 14.dp).fillMaxWidth().height(1.dp).background(Palette.hairline))
            row()
        }
    }
}

@Composable
fun SettingsRow(onClick: (() -> Unit)? = null, enabled: Boolean = true, content: @Composable RowScope.() -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth()
            .then(if (onClick != null) Modifier.clickable(enabled = enabled, onClick = onClick) else Modifier)
            .defaultMinSize(minHeight = 48.dp)
            .padding(horizontal = 14.dp, vertical = 8.dp)
            .alpha(if (enabled) 1f else 0.5f),
        content = content,
    )
}

@Composable
fun BackButton(onBack: () -> Unit) = GlassIconButton(Icons.Rounded.ChevronLeft, "Back", GlassTint.Panel, onClick = onBack)

// Avatars

private val avatarCache = LruCache<String, ImageBitmap>(64)

/** GitHub avatars by login, with a monogram while loading or offline. */
@Composable
fun Avatar(login: String, size: Dp) {
    val image by produceState(avatarCache.get(login), login) {
        if (value != null || login.isEmpty()) return@produceState
        value = withContext(Dispatchers.IO) {
            runCatching {
                val connection = URL("https://github.com/$login.png?size=${(size.value * 3).toInt()}").openConnection() as HttpURLConnection
                connection.connectTimeout = 8000
                connection.readTimeout = 8000
                connection.inputStream.use { BitmapFactory.decodeStream(it) }?.asImageBitmap()
            }.getOrNull()
        }?.also { avatarCache.put(login, it) }
    }
    Box(Modifier.size(size).clip(CircleShape).background(Palette.selected), contentAlignment = Alignment.Center) {
        val bitmap = image
        if (bitmap != null) {
            Image(bitmap, null, contentScale = ContentScale.Crop, modifier = Modifier.size(size))
        } else {
            Text(login.take(1).uppercase(), style = ui(size.value * 0.45f, FontWeight.SemiBold), color = Palette.text)
        }
    }
}

// Haptics

class Haptics(private val view: android.view.View) {
    fun success() = view.performHapticFeedback(if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.CONFIRM else HapticFeedbackConstants.VIRTUAL_KEY)
    fun warning() = view.performHapticFeedback(if (Build.VERSION.SDK_INT >= 30) HapticFeedbackConstants.REJECT else HapticFeedbackConstants.LONG_PRESS)
    fun selection() = view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
    fun tap() = view.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)

    /** A slide reached the point where letting go does something. */
    fun threshold() = view.performHapticFeedback(if (Build.VERSION.SDK_INT >= 34) HapticFeedbackConstants.GESTURE_THRESHOLD_ACTIVATE else HapticFeedbackConstants.VIRTUAL_KEY)
}

@Composable
fun rememberHaptics(): Haptics {
    val view = LocalView.current
    return remember(view) { Haptics(view) }
}

/** Fires `action` whenever `key` changes after the first composition. */
@Composable
fun <T> OnChange(key: T, action: (T) -> Unit) {
    val first = remember { mutableStateOf(true) }
    LaunchedEffect(key) {
        if (first.value) first.value = false else action(key)
    }
}

@Composable
fun EllipsizedText(text: String, style: androidx.compose.ui.text.TextStyle, color: Color, modifier: Modifier = Modifier) {
    Text(text, style = style, color = color, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = modifier)
}
