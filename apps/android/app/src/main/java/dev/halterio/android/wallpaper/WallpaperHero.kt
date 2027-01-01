package dev.halterio.android.wallpaper

import android.graphics.BlurMaskFilter
import android.graphics.PorterDuff
import android.graphics.PorterDuffXfermode
import androidx.compose.animation.Crossfade
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.BlendMode
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.CompositingStrategy
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.Paint
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.drawIntoCanvas
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.nativeCanvas
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import dev.halterio.android.design.LocalWallpaper
import dev.halterio.android.design.Metrics
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

object Hero {
    /** `NEW_THREAD_BACKGROUND_VIEWPORT_RATIO`. */
    const val CANVAS_RATIO = 0.72f

    /** `NEW_THREAD_BACKGROUND_FROSTED_OPACITY`. */
    const val FROSTED_OPACITY = 0.84f

    /** `CUTOUT_REVEAL_OPACITY`: the unmasked underlay that softens the cutout. */
    const val CUTOUT_REVEAL = 0.5f

    /** Alpha falls from the top to nothing at the bottom across the full height (`bottom_fade`). */
    val fade = Brush.verticalGradient(
        0f to Color.Black,
        0.38f to Color.Black.copy(alpha = 0.72f),
        0.72f to Color.Black.copy(alpha = 0.22f),
        1f to Color.Transparent,
    )

    /** Titles and group labels sit directly on the wallpaper. Only the image fades. */
    val headerFade = Brush.verticalGradient(
        0f to Color.Black,
        0.21f to Color.Black.copy(alpha = 0.39f),
        0.36f to Color.Black.copy(alpha = 0.25f),
        0.72f to Color.Black.copy(alpha = 0.14f),
        1f to Color.Transparent,
    )
}

/**
 * The background image as the desktop paints it behind the new-session
 * composer (`shell.rs::new_thread_background`, `new_thread_background_mask.rs`):
 * cover-cropped with the stored framing, faded over its full height, at 84%
 * under frost, and feathered out behind the composer when `cutout` is set
 * (in the hero's pixels).
 */
@Composable
fun WallpaperHero(
    height: Dp,
    modifier: Modifier = Modifier,
    cutout: Rect? = null,
    image: ImageBitmap? = null,
    adjustment: WallpaperAdjustment? = null,
    tabHeader: Boolean = false,
) {
    val store = LocalWallpaper.current
    val art = image ?: store.rendered
    val framing = adjustment ?: store.adjustment
    val opacity = if (store.glass == WallpaperStore.Glass.Opaque) 1f else Hero.FROSTED_OPACITY
    Box(modifier.fillMaxWidth().height(height)) {
        Crossfade(art, animationSpec = tween(450), label = "hero") { bitmap ->
            if (bitmap != null) {
                Canvas(Modifier.fillMaxSize().graphicsLayer(alpha = opacity, compositingStrategy = CompositingStrategy.Offscreen)) {
                    drawHero(bitmap, framing, cutout, if (tabHeader) Hero.headerFade else Hero.fade)
                }
            }
        }
    }
}

private fun DrawScope.drawHero(image: ImageBitmap, adjustment: WallpaperAdjustment, cutout: Rect?, fade: Brush) {
    val frame = WallpaperFraming.fitted(
        image.width.toDouble(), image.height.toDouble(), size.width.toDouble(), size.height.toDouble(), adjustment,
    ) ?: return
    val bounds = Rect(0f, 0f, size.width, size.height)
    fun art() = drawImage(
        image,
        dstOffset = IntOffset(frame.x.roundToInt(), frame.y.roundToInt()),
        dstSize = IntSize(frame.width.roundToInt(), frame.height.roundToInt()),
    )
    drawIntoCanvas { canvas ->
        if (cutout != null) {
            canvas.saveLayer(bounds, Paint().apply { alpha = Hero.CUTOUT_REVEAL })
            art()
            drawRect(Hero.fade, blendMode = BlendMode.DstIn)
            canvas.restore()
        }
        canvas.saveLayer(bounds, Paint())
        art()
        drawRect(fade, blendMode = BlendMode.DstIn)
        if (cutout != null) {
            // The fade minus a feathered hole from the composer's top through the
            // hero's bottom, so the image never fades back in under the composer.
            val clearance = 8.dp.toPx()
            val top = cutout.top - clearance
            val bottom = max(cutout.bottom, size.height) + clearance
            // Desktop feather: 52% of the hero height, clamped 120–280 px.
            val feather = min(280f, max(120f, size.height / density * 0.52f)) / 5 * density
            val radius = Metrics.composerRadius.toPx() + clearance
            val paint = android.graphics.Paint(android.graphics.Paint.ANTI_ALIAS_FLAG).apply {
                xfermode = PorterDuffXfermode(PorterDuff.Mode.DST_OUT)
                maskFilter = BlurMaskFilter(feather, BlurMaskFilter.Blur.NORMAL)
            }
            canvas.nativeCanvas.drawRoundRect(cutout.left - clearance, top, cutout.right + clearance, bottom, radius, radius, paint)
        }
        canvas.restore()
    }
}

/**
 * Keeps the status bar, large titles and header pills legible where they sit
 * on the image's bright top. The desktop has nothing there, so it needs none.
 */
@Composable
fun HeroScrim(height: Dp, modifier: Modifier = Modifier) {
    Box(
        modifier.fillMaxWidth().height(height)
            .background(Brush.verticalGradient(listOf(Color(0x7A21222C), Color(0x0021222C)))),
    )
}
