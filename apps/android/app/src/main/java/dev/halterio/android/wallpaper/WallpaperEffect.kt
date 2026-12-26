package dev.halterio.android.wallpaper

import kotlin.math.max
import kotlin.math.min
import kotlin.math.sqrt

/** The desktop's background treatments (`NewThreadBackgroundEffect`). */
enum class WallpaperEffect(val wire: String, val label: String) {
    None("none", "None"),
    Dither("dither", "Dither"),
    Ascii("ascii", "ASCII"),
    Halftone("halftone", "Halftone"),
    Scanlines("scanlines", "Scanlines");

    companion object {
        fun of(wire: String?): WallpaperEffect? = entries.firstOrNull { it.wire == wire }
    }
}

private fun u8(value: Double): Byte = value.toInt().coerceIn(0, 255).toByte()
private fun Byte.u(): Int = toInt() and 0xFF

/**
 * An RGBA8 copy of the source, thumbnailed, plus its luma. Effects are pixel
 * operations on it, ported line for line from
 * `crates/ui/src/new_thread_background_effects.rs` (through the iOS port).
 */
class WallpaperRaster(val width: Int, val height: Int, /** RGBA, row-major. */ val rgba: ByteArray) {
    val luma: ByteArray

    init {
        require(rgba.size == width * height * 4)
        // `image::DynamicImage::to_luma8` weights (Rec. 709).
        luma = ByteArray(width * height) { i ->
            val r = rgba[i * 4].u(); val g = rgba[i * 4 + 1].u(); val b = rgba[i * 4 + 2].u()
            min(255L, Math.round(0.2126 * r + 0.7152 * g + 0.0722 * b)).toInt().toByte()
        }
    }

    private fun at(x: Int, y: Int) = (y * width + x) * 4

    /** The treatment's pixels, same size as the raster. */
    fun render(effect: WallpaperEffect, light: Boolean = false): ByteArray = when (effect) {
        // Dither and None ignore the appearance on the desktop too.
        WallpaperEffect.None -> rgba
        WallpaperEffect.Dither -> dither()
        WallpaperEffect.Halftone -> halftone(light)
        WallpaperEffect.Ascii -> ascii(light)
        WallpaperEffect.Scanlines -> scanlines(light)
    }

    /** Every third row at 52%, toward white in light mode. */
    fun scanlines(light: Boolean): ByteArray {
        val out = rgba.copyOf()
        for (y in 0 until height step 3) {
            for (x in 0 until width) {
                val i = at(x, y)
                for (c in 0 until 3) {
                    val value = rgba[i + c].u().toDouble()
                    out[i + c] = u8(if (light) value + (255 - value) * (1 - 0.52) else value * 0.52)
                }
            }
        }
        return out
    }

    /**
     * 2×2 dots against a 4×4 Bayer threshold on peak brightness: bright dots go
     * to full saturation of their hue, dark ones to 8%.
     */
    fun dither(): ByteArray {
        val bayer = arrayOf(
            doubleArrayOf(0.0, 8.0, 2.0, 10.0), doubleArrayOf(12.0, 4.0, 14.0, 6.0),
            doubleArrayOf(3.0, 11.0, 1.0, 9.0), doubleArrayOf(15.0, 7.0, 13.0, 5.0),
        )
        val out = ByteArray(rgba.size)
        for (y in 0 until height step 2) {
            for (x in 0 until width step 2) {
                val p = at(min(x + 1, width - 1), min(y + 1, height - 1))
                val r = rgba[p].u(); val g = rgba[p + 1].u(); val b = rgba[p + 2].u(); val a = rgba[p + 3]
                val peak = max(r, max(g, b)).toDouble()
                val threshold = bayer[(y / 2) % 4][(x / 2) % 4]
                val bright = peak / 255 > (threshold + 0.5) / 16
                val gain = if (bright) 255 / max(peak, 1.0) else 0.08
                val dot = intArrayOf(r, g, b).map { min(255L, Math.round(it * gain)).toInt().toByte() }
                for (dy in 0 until min(2, height - y)) {
                    for (dx in 0 until min(2, width - x)) {
                        val i = at(x + dx, y + dy)
                        out[i] = dot[0]; out[i + 1] = dot[1]; out[i + 2] = dot[2]; out[i + 3] = a
                    }
                }
            }
        }
        return out
    }

    /**
     * 4px cells; each dot's radius follows the cell's luma. 60% source under
     * 40% dots on black (white in light mode) paper.
     */
    fun halftone(light: Boolean): ByteArray {
        val paper = if (light) 255.0 else 0.0
        val out = ByteArray(rgba.size) { paper.toInt().toByte() }
        for (y in 0 until height step 4) {
            for (x in 0 until width step 4) {
                var l = luma[y * width + x].u().toDouble()
                if (light) l = 255 - l
                val radius = 2 * (0.3 + 0.7 * sqrt(l / 255))
                val d = at(min(x + 2, width - 1), min(y + 2, height - 1))
                val dr = rgba[d].u(); val dg = rgba[d + 1].u(); val db = rgba[d + 2].u(); val da = rgba[d + 3].u()
                for (dy in 0 until min(4, height - y)) {
                    for (dx in 0 until min(4, width - x)) {
                        val distance = sqrt((dx - 1.5) * (dx - 1.5) + (dy - 1.5) * (dy - 1.5))
                        val coverage = min(1.0, max(0.0, radius + 0.5 - distance)) * da / 255
                        val i = at(x + dx, y + dy)
                        fun blend(source: Int, dot: Int): Byte = u8(source * 0.6 + (dot * coverage + paper * (1 - coverage)) * 0.4)
                        out[i] = blend(rgba[i].u(), dr)
                        out[i + 1] = blend(rgba[i + 1].u(), dg)
                        out[i + 2] = blend(rgba[i + 2].u(), db)
                        out[i + 3] = rgba[i + 3]
                    }
                }
            }
        }
        return out
    }

    /** 6×8 cells of five-column bitmap glyphs picked by density; 60% image under 40% glyph (or paper). */
    fun ascii(light: Boolean): ByteArray {
        val glyphs = arrayOf(
            intArrayOf(0, 0, 0, 0, 0, 0, 0),
            intArrayOf(0, 0, 0, 0, 0, 4, 0),
            intArrayOf(0, 4, 0, 0, 4, 0, 0),
            intArrayOf(0, 0, 0, 14, 0, 0, 0),
            intArrayOf(0, 0, 14, 0, 14, 0, 0),
            intArrayOf(0, 4, 4, 31, 4, 4, 0),
            intArrayOf(0, 21, 14, 31, 14, 21, 0),
            intArrayOf(10, 10, 31, 10, 31, 10, 10),
            intArrayOf(17, 2, 4, 4, 8, 16, 17),
            intArrayOf(14, 17, 23, 21, 23, 16, 14),
        )
        val paper = if (light) 255.0 else 0.0
        val out = rgba.copyOf()
        for (y in 0 until height) {
            for (x in 0 until width) {
                val sx = min(x / 6 * 6 + 3, width - 1)
                val sy = min(y / 8 * 8 + 4, height - 1)
                val sample = sy * width + sx
                val density = if (light) 255.0 - luma[sample].u() else luma[sample].u().toDouble()
                val index = (sqrt(density / 255) * 9).toInt()
                // Row 7 of a cell is spacing; the glyph rows are 0…6.
                val ink = x % 6 < 5 && y % 8 < 7 && (glyphs[index][y % 8] and (1 shl (4 - x % 6))) != 0
                val i = at(x, y)
                val s = sample * 4
                for (c in 0 until 3) {
                    out[i + c] = u8(rgba[i + c].u() * 0.6 + if (ink) rgba[s + c].u() * 0.4 else paper * 0.4)
                }
            }
        }
        return out
    }

    /** The average color, for "Tint glass from image" (0…1 per channel). */
    fun averageColor(): Triple<Double, Double, Double> {
        var r = 0.0; var g = 0.0; var b = 0.0
        val step = max(1, (width * height) / 4096)
        var count = 0.0
        for (i in 0 until width * height step step) {
            r += rgba[i * 4].u(); g += rgba[i * 4 + 1].u(); b += rgba[i * 4 + 2].u()
            count += 1
        }
        return Triple(r / count / 255, g / count / 255, b / count / 255)
    }
}

/** Viewport-independent framing (`NewThreadBackgroundAdjustment`), stored with the image. */
data class WallpaperAdjustment(
    /** 0 left … 1 right, when the cover crop overflows horizontally. */
    val focalX: Double = 0.5,
    /** 0 top … 1 bottom. */
    val focalY: Double = 0.5,
    /** Applied after the image has been scaled to cover the viewport. */
    val zoom: Double = 1.0,
) {
    val normalized: WallpaperAdjustment
        get() {
            fun clamp(value: Double, low: Double, high: Double, fallback: Double) =
                if (value.isFinite()) min(high, max(low, value)) else fallback
            return WallpaperAdjustment(clamp(focalX, 0.0, 1.0, 0.5), clamp(focalY, 0.0, 1.0, 0.5), clamp(zoom, MIN_ZOOM, MAX_ZOOM, 1.0))
        }

    companion object {
        const val MIN_ZOOM = 1.0
        const val MAX_ZOOM = 4.0
    }
}

data class FramedRect(val x: Double, val y: Double, val width: Double, val height: Double)

object WallpaperFraming {
    /**
     * Where the image lands (`new_thread_background_mask::fitted_geometry`):
     * scaled to cover `bounds`, then zoomed, then shifted by the focal point
     * across whatever overflows.
     */
    fun fitted(sourceW: Double, sourceH: Double, boundsW: Double, boundsH: Double, adjustment: WallpaperAdjustment): FramedRect? {
        if (boundsW <= 0 || boundsH <= 0 || sourceW <= 0 || sourceH <= 0) return null
        val a = adjustment.normalized
        val cover = max(boundsW / sourceW, boundsH / sourceH)
        val width = max(sourceW * cover * a.zoom, boundsW)
        val height = max(sourceH * cover * a.zoom, boundsH)
        val overflowX = max(0.0, width - boundsW)
        val overflowY = max(0.0, height - boundsH)
        return FramedRect(-overflowX * a.focalX, -overflowY * a.focalY, width, height)
    }

    /** A drag of `dx`, `dy` (`pan_adjustment`). */
    fun panned(
        adjustment: WallpaperAdjustment, dx: Double, dy: Double,
        sourceW: Double, sourceH: Double, boundsW: Double, boundsH: Double,
    ): WallpaperAdjustment {
        val fitted = fitted(sourceW, sourceH, boundsW, boundsH, adjustment) ?: return adjustment
        var next = adjustment.normalized
        val overflowX = fitted.width - boundsW
        val overflowY = fitted.height - boundsH
        if (overflowX > 0) next = next.copy(focalX = next.focalX - dx / overflowX)
        if (overflowY > 0) next = next.copy(focalY = next.focalY - dy / overflowY)
        return next.normalized
    }
}
