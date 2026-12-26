package dev.halterio.android.wallpaper

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.net.Uri
import android.os.Build
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import dev.halterio.android.R
import dev.halterio.android.link.Wire
import dev.halterio.android.link.bool
import dev.halterio.android.link.obj
import dev.halterio.android.link.parseJson
import dev.halterio.android.link.str
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kotlinx.serialization.json.JsonObject
import kotlinx.serialization.json.doubleOrNull
import kotlinx.serialization.json.jsonPrimitive
import java.io.File
import java.io.FileOutputStream
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * The device-local background image and how it's treated, persisted like the
 * desktop's `newThreadComposerBackground` (mobile-app.md §5.2). Main thread.
 */
class WallpaperStore(private val context: Context, private val directory: File?) {
    /**
     * The desktop's `SurfacePreference`, minus "Theme default" (Halterio Dark
     * recommends frost, so default and Frosted are the same here).
     */
    enum class Glass(val label: String) { Frosted("Frosted"), Opaque("Opaque") }

    private data class Settings(
        val hasImage: Boolean = false,
        val effect: WallpaperEffect = WallpaperEffect.None,
        val adjustment: WallpaperAdjustment = WallpaperAdjustment(),
        val tintGlass: Boolean = false,
        val glass: Glass = Glass.Frosted,
    )

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)

    var rendered by mutableStateOf<ImageBitmap?>(null)
        private set
    var thumbnails by mutableStateOf(mapOf<WallpaperEffect, ImageBitmap>())
        private set

    /** Bumped whenever `rendered` changes, so the hero crossfades. */
    var version by mutableStateOf(0)
        private set
    var glassWash by mutableStateOf<Color?>(null)
        private set

    private var settings by mutableStateOf(Settings())
    private var raster: WallpaperRaster? = null
    private var thumbnailRaster: WallpaperRaster? = null

    val hasImage: Boolean get() = settings.hasImage
    var effect: WallpaperEffect
        get() = settings.effect
        set(value) {
            settings = settings.copy(effect = value); save(); rerender()
        }
    var adjustment: WallpaperAdjustment
        get() = settings.adjustment
        set(value) {
            settings = settings.copy(adjustment = value.normalized); save()
        }
    var tintGlass: Boolean
        get() = settings.tintGlass
        set(value) {
            settings = settings.copy(tintGlass = value); save(); updateWash()
        }
    var glass: Glass
        get() = settings.glass
        set(value) {
            settings = settings.copy(glass = value); save()
        }

    val sourceSize: Pair<Int, Int>? get() = raster?.let { it.width to it.height }

    private val imageFile get() = directory?.let { File(it, "background.jpg") }
    private val settingsFile get() = directory?.let { File(it, "settings.json") }

    init {
        val firstLaunch = settingsFile?.exists() != true
        settingsFile?.takeIf { it.exists() }?.let { file ->
            runCatching { (parseJson(file.readText()) as? JsonObject)?.let(::decode) }.getOrNull()?.let { settings = it }
        }
        val saved = imageFile?.takeIf { settings.hasImage && it.exists() }
        if (saved != null) {
            load { BitmapFactory.decodeFile(saved.path) }
        } else if (firstLaunch) {
            // A fresh install shows the Halterio artwork; Remove turns it off for good.
            settings = settings.copy(hasImage = true)
            save()
            load {
                BitmapFactory.decodeResource(context.resources, R.drawable.sample_wallpaper)?.also { writeJpeg(it) }
            }
        }
    }

    // Changes

    suspend fun setImage(uri: Uri) {
        val bitmap = withContext(Dispatchers.IO) {
            val source = decode(uri) ?: throw WallpaperException()
            // Store a bounded JPEG: the hero never needs more than ~2k pixels.
            scaled(source, 2400).also { writeJpeg(it) }
        }
        settings = settings.copy(hasImage = true, adjustment = WallpaperAdjustment())
        save()
        load { bitmap }
    }

    fun remove() {
        settings = settings.copy(hasImage = false)
        save()
        imageFile?.delete()
        raster = null
        thumbnailRaster = null
        rendered = null
        thumbnails = emptyMap()
        glassWash = null
        version += 1
    }

    // Rendering

    private fun load(read: () -> Bitmap?) {
        scope.launch {
            val (hero, thumb) = withContext(Dispatchers.Default) {
                val bitmap = read() ?: return@withContext null to null
                raster(bitmap, HERO_PIXELS) to raster(bitmap, THUMBNAIL_PIXELS)
            }
            if (hero == null) return@launch
            raster = hero
            thumbnailRaster = thumb
            updateWash()
            rerender()
            renderThumbnails()
        }
    }

    private fun rerender() {
        val raster = raster ?: return
        val effect = settings.effect
        scope.launch {
            val image = withContext(Dispatchers.Default) { bitmap(raster.render(effect), raster.width, raster.height) }
            if (effect != settings.effect) return@launch
            rendered = image
            version += 1
        }
    }

    private fun renderThumbnails() {
        val raster = thumbnailRaster ?: return
        scope.launch {
            thumbnails = withContext(Dispatchers.Default) {
                WallpaperEffect.entries.associateWith { bitmap(raster.render(it), raster.width, raster.height) }
            }
        }
    }

    private fun updateWash() {
        val raster = thumbnailRaster
        glassWash = if (settings.tintGlass && raster != null) {
            val (r, g, b) = raster.averageColor()
            Color(r.toFloat(), g.toFloat(), b.toFloat())
        } else {
            null
        }
    }

    private fun save() {
        val file = settingsFile ?: return
        file.parentFile?.mkdirs()
        val s = settings
        file.writeText(
            Wire.json(
                "hasImage" to s.hasImage, "effect" to s.effect.wire, "tintGlass" to s.tintGlass, "glass" to s.glass.name,
                "adjustment" to mapOf("focalX" to s.adjustment.focalX, "focalY" to s.adjustment.focalY, "zoom" to s.adjustment.zoom),
            ),
        )
    }

    private fun decode(o: JsonObject): Settings {
        val a = o.obj("adjustment")
        fun d(key: String, fallback: Double) = a?.get(key)?.let { runCatching { it.jsonPrimitive.doubleOrNull }.getOrNull() } ?: fallback
        return Settings(
            hasImage = o.bool("hasImage", false),
            effect = WallpaperEffect.of(o.str("effect")) ?: WallpaperEffect.None,
            adjustment = WallpaperAdjustment(d("focalX", 0.5), d("focalY", 0.5), d("zoom", 1.0)).normalized,
            tintGlass = o.bool("tintGlass", false),
            glass = Glass.entries.firstOrNull { it.name == o.str("glass") } ?: Glass.Frosted,
        )
    }

    private fun writeJpeg(bitmap: Bitmap) {
        val file = imageFile ?: return
        file.parentFile?.mkdirs()
        val temp = File(file.parentFile, "background.jpg.tmp")
        FileOutputStream(temp).use { bitmap.compress(Bitmap.CompressFormat.JPEG, 90, it) }
        temp.renameTo(file)
    }

    private fun decode(uri: Uri): Bitmap? = runCatching {
        if (Build.VERSION.SDK_INT >= 28) {
            // ImageDecoder applies the EXIF rotation people expect.
            ImageDecoder.decodeBitmap(ImageDecoder.createSource(context.contentResolver, uri)) { decoder, info, _ ->
                decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                val side = max(info.size.width, info.size.height)
                if (side > 2400) decoder.setTargetSampleSize(side / 2400)
            }
        } else {
            context.contentResolver.openInputStream(uri)?.use { BitmapFactory.decodeStream(it) }
        }
    }.getOrNull()

    companion object {
        /**
         * Long side of the rasterized hero. The desktop sizes effect cells in
         * image pixels; this keeps a halftone cell a few device pixels wide.
         */
        const val HERO_PIXELS = 1500
        const val THUMBNAIL_PIXELS = 360

        fun directory(context: Context) = File(context.filesDir, "Wallpaper")

        private fun scaled(bitmap: Bitmap, maxPixel: Int): Bitmap {
            val scale = min(1.0, maxPixel.toDouble() / max(bitmap.width, bitmap.height))
            if (scale >= 1.0 && bitmap.config == Bitmap.Config.ARGB_8888) return bitmap
            val w = max(1, (bitmap.width * scale).roundToInt())
            val h = max(1, (bitmap.height * scale).roundToInt())
            return Bitmap.createScaledBitmap(bitmap, w, h, true).copy(Bitmap.Config.ARGB_8888, false)
        }

        /** Draw `bitmap` into an RGBA buffer no larger than `maxPixel` on its long side. */
        fun raster(bitmap: Bitmap, maxPixel: Int): WallpaperRaster {
            val scaled = scaled(bitmap, maxPixel)
            val pixels = IntArray(scaled.width * scaled.height)
            scaled.getPixels(pixels, 0, scaled.width, 0, 0, scaled.width, scaled.height)
            val rgba = ByteArray(pixels.size * 4)
            for (i in pixels.indices) {
                val p = pixels[i]
                rgba[i * 4] = (p shr 16).toByte()
                rgba[i * 4 + 1] = (p shr 8).toByte()
                rgba[i * 4 + 2] = p.toByte()
                rgba[i * 4 + 3] = (p ushr 24).toByte()
            }
            return WallpaperRaster(scaled.width, scaled.height, rgba)
        }

        fun bitmap(rgba: ByteArray, width: Int, height: Int): ImageBitmap {
            val pixels = IntArray(width * height) { i ->
                ((rgba[i * 4 + 3].toInt() and 0xFF) shl 24) or ((rgba[i * 4].toInt() and 0xFF) shl 16) or
                    ((rgba[i * 4 + 1].toInt() and 0xFF) shl 8) or (rgba[i * 4 + 2].toInt() and 0xFF)
            }
            return Bitmap.createBitmap(pixels, width, height, Bitmap.Config.ARGB_8888).asImageBitmap()
        }
    }
}

class WallpaperException : Exception("That image can’t be opened. Try a JPEG, PNG, WebP or HEIC.")
