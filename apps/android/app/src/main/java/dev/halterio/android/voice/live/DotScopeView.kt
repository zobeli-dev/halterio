// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
package dev.halterio.android.voice.live

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.BitmapShader
import android.graphics.ColorSpace
import android.graphics.RuntimeShader
import android.graphics.Shader
import android.os.Build
import android.util.Half
import android.util.Log
import androidx.annotation.RequiresApi
import androidx.compose.foundation.Canvas
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.runtime.withFrameNanos
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ShaderBrush
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.unit.IntSize
import androidx.core.graphics.createBitmap
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.currentStateAsState
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import java.nio.ByteBuffer
import java.nio.ByteOrder
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow

/** Room (dp) the scope leaves at each end for the bar's buttons. */
data class DotScopeInsets(val leading: Float, val trailing: Float)

/**
 * The dictation bar's visual: an LED dot-matrix oscilloscope where two braided traces in warm
 * pearl follow [DictationLevels], leaving phosphor trails over a soft glow behind each button.
 * Under Reduce Motion it is the quiet state, still; in the background it stops drawing.
 *
 * From Android 13 an AGSL [RuntimeShader] ([DotScopeShaders]) draws it; before that the same lit
 * grid is drawn as plain dots ([drawPlainDots]). A `withFrameNanos` loop advances the plain-object
 * [DotScopeRenderer] only while the app is on screen; a paused scope keeps its last frame and
 * resumes with a reset clock, so it never fast-forwards. After [DotScopeRenderer.QUIET_AFTER] of
 * silence only the slow carrier moves, so it draws every other frame.
 */
@Composable
fun DotScopeView(insets: DotScopeInsets, reduceMotion: Boolean, modifier: Modifier = Modifier) {
    val lifecycle by LocalLifecycleOwner.current.lifecycle.currentStateAsState()
    val scope = remember { DotScopeRenderer() }
    val density = LocalDensity.current.density
    var size by remember { mutableStateOf(IntSize.Zero) }
    var frame by remember { mutableIntStateOf(0) }
    val current by rememberUpdatedState(insets)
    val isPaused = !lifecycle.isAtLeast(Lifecycle.State.RESUMED)
    LaunchedEffect(scope, isPaused, reduceMotion, size, density, if (reduceMotion) insets else Unit) {
        if (size.width <= 0 || size.height <= 0 || isPaused) return@LaunchedEffect
        scope.resetClock()
        if (reduceMotion) {
            // Still: drawn only when something changes.
            if (scope.render(System.nanoTime() / 1e9, size, density, current, level = 0f, isStill = true)) frame++
            return@LaunchedEffect
        }
        var frames = 0L
        while (true) {
            val nanos = withFrameNanos { it }
            frames++
            if (!DotScopeRenderer.drawsFrame(isQuiet = scope.isQuiet, frame = frames)) continue
            if (scope.render(nanos / 1e9, size, density, current, DictationLevels.level, isStill = false)) frame++
        }
    }
    Canvas(modifier.onSizeChanged { size = it }.clearAndSetSemantics {}) {
        @Suppress("UNUSED_EXPRESSION") frame
        scope.draw(this)
    }
}

/** Warm pearl on the dark canvas; the core is where a trace burns brightest. */
private object Pearl {
    val base = floatArrayOf(0.86f, 0.83f, 0.77f, 1f)
    val core = floatArrayOf(0.98f, 0.96f, 0.92f, 1f)
}

/**
 * Steps the scope's simulation at a fixed rate and draws the lit grid. A plain object, one per
 * mounted scope. Publication is main thread only; simulation and half-float packing run on
 * Default. The mutex covers both, so frames never advance the simulation or reuse its buffer
 * concurrently.
 */
class DotScopeRenderer {
    private var simulation = DotScopeSimulation()
    private var lastFrame: Double? = null
    private val frameMutex = Mutex()
    private var clockGeneration = 0L // Main thread; snapshotted with each request.
    private var simulatedGeneration = -1L // Worker, under frameMutex.

    /** The window eases to new insets as the bar's buttons come and go. */
    private var insets: ScopeVector2? = null

    /** When a voice was last above [QUIET_LEVEL]. Worker, under frameMutex. */
    private var lastHeard = Double.NEGATIVE_INFINITY

    /** Nothing on screen moves faster than a slow breath: half the frame rate draws the same picture. */
    @Volatile
    var isQuiet = false
        private set

    private var grid: DotScopeGrid? = null
    private var field = FloatArray(0)
    private val shader = if (Build.VERSION.SDK_INT >= 33) {
        runCatching { ScopeShader() }.onFailure { Log.w("Dictation", "The scope’s shader failed (${it.javaClass.simpleName})") }.getOrNull()
    } else {
        null
    }

    /** Without the shader: the last frame's light, one value per dot. */
    private var plain: PlainFrame? = null

    private class PlainFrame(val grid: DotScopeGrid, val light: FloatArray, val insets: ScopeVector2)

    /** After a pause the scope resumes where it was instead of fast-forwarding. */
    fun resetClock() {
        clockGeneration++
    }

    /** One awaited request per display frame, not a queue of work that can outlive its view. */
    suspend fun render(nowSeconds: Double, size: IntSize, scale: Float, target: DotScopeInsets, level: Float, isStill: Boolean): Boolean {
        val generation = clockGeneration
        return frameMutex.withLock {
            if (generation != clockGeneration || size.width < 1 || size.height < 1 || scale <= 0f) return@withLock false
            val next = DotScopeGrid(pixelWidth = size.width, pixelHeight = size.height, scale = scale)
            if (next != grid) {
                grid = next
                field = FloatArray(max(1, next.count) * 4)
                if (Build.VERSION.SDK_INT >= 33) shader?.resize(next)
            }
            val frame = withContext(Dispatchers.Default) {
                if (simulatedGeneration != generation) {
                    lastFrame = null
                    simulatedGeneration = generation
                }
                simulate(next, nowSeconds, ScopeVector2(target.leading, target.trailing), level, isStill)
                if (Build.VERSION.SDK_INT >= 33 && shader != null) {
                    shader.pack(next, field)
                    null
                } else {
                    PlainFrame(next, FloatArray(next.count) { 1 - (1 - min(1f, field[it * 4])) * (1 - min(1f, field[it * 4 + 1])) }, simulation.windowInsets)
                }
            }
            // A reset also rejects an old surface's completed frame.
            if (generation != clockGeneration) return@withLock false
            if (frame != null) plain = frame else if (Build.VERSION.SDK_INT >= 33) shader?.publish(next, simulation)
            true
        }
    }

    fun draw(scope: DrawScope) = with(scope) {
        if (Build.VERSION.SDK_INT >= 33 && shader != null) {
            shader.brush?.let { drawRect(it) }
        } else {
            plain?.let { drawPlainDots(it) }
        }
    }

    /** The shader's dots without its bloom and glow. */
    private fun DrawScope.drawPlainDots(frame: PlainFrame) {
        val grid = frame.grid
        val color = Color(Pearl.core[0], Pearl.core[1], Pearl.core[2])
        for (column in 0 until grid.columns) {
            val x = grid.columnX(column.toFloat())
            val room = min((x - frame.insets.x) / 24f, (grid.width - x - frame.insets.y) / 24f).coerceIn(0f, 1f)
            if (room <= 0f) continue
            for (row in 0 until grid.rows) {
                val light = frame.light[row * grid.columns + column]
                val alpha = (0.06f + 0.9f * light.pow(0.9f)) * room
                val radius = (0.25f + 0.17f * light.pow(0.6f)) * grid.pitch
                drawCircle(color, radius, Offset(grid.originX + (column + 0.5f) * grid.pitch, grid.originY + (row + 0.5f) * grid.pitch), alpha)
            }
        }
    }

    private fun simulate(grid: DotScopeGrid, nowSeconds: Double, target: ScopeVector2, level: Float, isStill: Boolean) {
        if (isStill) {
            simulation = DotScopeSimulation.still(connected = true)
            isQuiet = true
            insets = target
            simulation.windowInsets = target
        } else {
            val elapsed = (nowSeconds - (lastFrame ?: nowSeconds)).coerceIn(0.0, 0.1)
            lastFrame = nowSeconds
            val eased = insets?.let {
                val k = min(1f, elapsed.toFloat() * 12)
                ScopeVector2(it.x + (target.x - it.x) * k, it.y + (target.y - it.y) * k)
            } ?: target
            insets = eased
            simulation.windowInsets = eased
            simulation.advance(elapsed, you = level, agent = level * 0.85f, connected = true)
            if (level > QUIET_LEVEL) lastHeard = nowSeconds
            isQuiet = isQuiet(lastHeard = lastHeard, now = nowSeconds)
        }
        simulation.render(grid, field)
    }

    companion object {
        const val QUIET_LEVEL = 0.02f

        /** Long enough for the last syllable's trails to fade. */
        const val QUIET_AFTER = 1.5

        /** Silent long enough that only the slow carrier moves. */
        fun isQuiet(lastHeard: Double, now: Double): Boolean = now - lastHeard > QUIET_AFTER

        /** Whether display frame [frame] draws: all of them, or every other one while quiet. */
        fun drawsFrame(isQuiet: Boolean, frame: Long): Boolean = !isQuiet || frame % 2 == 0L
    }
}

/** The lit field as a half-float bitmap the AGSL shader reads, one texel per dot. */
@RequiresApi(33)
private class ScopeShader {
    private val shader = RuntimeShader(DotScopeShaders.dotScopeFragment)
    private var bitmap: Bitmap? = null
    private var published: Bitmap? = null
    private var pixels: ByteBuffer? = null

    /** Set once a frame has been drawn into it. */
    var brush: ShaderBrush? = null
        private set

    fun resize(grid: DotScopeGrid) {
        bitmap = createBitmap(grid.columns, grid.rows, Bitmap.Config.RGBA_F16, hasAlpha = true, colorSpace = ColorSpace.get(ColorSpace.Named.EXTENDED_SRGB))
        pixels = ByteBuffer.allocateDirect(grid.columns * grid.rows * 8).order(ByteOrder.nativeOrder())
    }

    // The texture holds raw half-float bits (`Half.toHalf` → `putShort`), read by the shader as data.
    @SuppressLint("HalfFloat")
    fun pack(grid: DotScopeGrid, field: FloatArray) {
        val buffer = pixels ?: return
        buffer.clear()
        val one = Half.toHalf(1f)
        for (n in 0 until grid.count) {
            for (c in 0..2) buffer.putShort(Half.toHalf(field[n * 4 + c]))
            buffer.putShort(one)
        }
        buffer.rewind()
    }

    fun publish(grid: DotScopeGrid, simulation: DotScopeSimulation) {
        val bitmap = bitmap ?: return
        pixels?.let(bitmap::copyPixelsFromBuffer)
        if (bitmap !== published) {
            shader.setInputBuffer(
                "field",
                BitmapShader(bitmap, Shader.TileMode.CLAMP, Shader.TileMode.CLAMP).apply { filterMode = BitmapShader.FILTER_MODE_NEAREST },
            )
            published = bitmap
        }
        val glow = simulation.glow
        val live = simulation.live
        val insets = simulation.windowInsets
        shader.setFloatUniform("grid", grid.pitch, grid.columns.toFloat(), grid.rows.toFloat(), grid.scale)
        shader.setFloatUniform("origin", grid.originX, grid.originY, grid.width, grid.height)
        shader.setFloatUniform("state", live, 1f, 1f, 1f)
        shader.setFloatUniform("window", insets.x, 24f, insets.y, 0f)
        shader.setFloatUniform("glow", glow.x, glow.y, simulation.breath, live)
        shader.setFloatUniform("you", Pearl.base)
        shader.setFloatUniform("youCore", Pearl.core)
        shader.setFloatUniform("agent", Pearl.base)
        shader.setFloatUniform("agentCore", Pearl.core)
        shader.setFloatUniform("bar", 0f, grid.width, 0f, 0f)
        shader.setFloatUniform("shape", grid.height / 2, 0f, 0f, 0f)
        if (brush == null) brush = ShaderBrush(shader)
    }
}
