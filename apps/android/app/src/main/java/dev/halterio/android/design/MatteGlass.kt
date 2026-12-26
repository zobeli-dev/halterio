package dev.halterio.android.design

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.runtime.Composable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.Modifier
import androidx.compose.ui.composed
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.compositeOver
import androidx.compose.ui.unit.dp
import dev.halterio.android.wallpaper.WallpaperStore

val LocalWallpaper = staticCompositionLocalOf<WallpaperStore> { error("No WallpaperStore") }

/**
 * The desktop's frosted material, matte: a flat tint and a 1px cool edge. No
 * specular highlight, gradient or inner shadow (§5.1). Compose can't blur
 * what's behind a view, so the tints are a little denser than the iOS ones,
 * which sit on a live blur.
 */
enum class GlassTint(val color: Color, val opaque: Color) {
    /** Panels and bars on the canvas. */
    Panel(Color(0xEB2E303D), Color(0xFF2E303D)),

    /** Controls that sit on the wallpaper (composer, header pills). */
    OverArt(Color(0xB8323442), Color(0xFF323543)),

    /** The composer on the plain canvas. */
    Flat(Color(0xF0323442), Color(0xFF323442)),
}

fun Modifier.matteGlass(tint: GlassTint = GlassTint.Panel, shape: Shape, edge: Boolean = true): Modifier = composed {
    val wallpaper = LocalWallpaper.current
    val wash = wallpaper.glassWash
    val fill = when {
        wallpaper.glass == WallpaperStore.Glass.Opaque -> tint.opaque
        wash != null -> wash.copy(alpha = 0.06f).compositeOver(tint.color.copy(alpha = 1f)).copy(alpha = tint.color.alpha)
        else -> tint.color
    }
    val base = background(fill, shape)
    if (edge) base.border(1.dp, Palette.edge, shape) else base
}

@Composable
fun glassFill(tint: GlassTint): Color =
    if (LocalWallpaper.current.glass == WallpaperStore.Glass.Opaque) tint.opaque else tint.color
