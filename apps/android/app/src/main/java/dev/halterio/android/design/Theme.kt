package dev.halterio.android.design

import androidx.compose.foundation.text.selection.LocalTextSelectionColors
import androidx.compose.foundation.text.selection.TextSelectionColors
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider

/** Material components (menus, sheets, switches, dialogs) in Halterio Dark. */
@Composable
fun HalterioTheme(content: @Composable () -> Unit) {
    val colors = darkColorScheme(
        primary = Palette.accent,
        onPrimary = Palette.onAccent,
        secondary = Palette.running,
        onSecondary = Palette.onAccent,
        background = Palette.canvas,
        onBackground = Palette.text,
        surface = Palette.panel,
        onSurface = Palette.text,
        surfaceVariant = Palette.selected,
        onSurfaceVariant = Palette.muted,
        surfaceContainer = Palette.panel,
        surfaceContainerHigh = Palette.popover,
        surfaceContainerLow = Palette.panel,
        outline = Palette.faint,
        outlineVariant = Palette.hairline,
        error = Palette.danger,
    )
    MaterialTheme(colorScheme = colors) {
        CompositionLocalProvider(
            LocalTextSelectionColors provides TextSelectionColors(Palette.accent, Palette.accent.copy(alpha = 0.35f)),
            content = content,
        )
    }
}
