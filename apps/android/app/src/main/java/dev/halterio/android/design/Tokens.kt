package dev.halterio.android.design

import android.content.res.AssetManager
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * Halterio Dark, "Wings" (docs/design/halterio-identity.md §2; the desktop's
 * `crates/theme/src/builtins/halterio.rs`). A calm Dracula-like gray, not indigo
 * (the owner's call, 2026-11-12); amber is the accent, one flat amber plate with
 * Ink is the primary action (never a gradient), periwinkle means running and amber
 * means "Needs you". The app is dark only, so Halterio Light's values are not used
 * here. Same table as the iOS app's `Palette`.
 */
object Palette {
    /** The conversation canvas: the desktop's shell, the gray plane people read on. */
    val canvas = Color(0xFF282A36)

    /** Settings cards and sheets: the desktop's card. */
    val panel = Color(0xFF2E303D)

    /** Selected rows, secondary buttons, user bubbles: the desktop's raised. */
    val selected = Color(0xFF3B3E4F)

    /** Menus and popovers: the desktop's popover. */
    val popover = Color(0xFF323543)

    /** The desktop's input plate (raised at 64%) flattened on its background. */
    val input = Color(0xFF323442)

    /** The desktop's border: white at 10%. */
    val edge = Color.White.copy(alpha = 0.10f)
    val hairline = Color.White.copy(alpha = 0.07f)

    val text = Color(0xFFF4F5FA)
    val muted = Color(0xFFC3C6D8)
    val faint = Color(0xFFA7AAC1)

    /** Toggles, caret, selection, focus. Ink on it. */
    val accent = Color(0xFFFF9F23)
    val onAccent = Color(0xFF0D0F3A)

    /** Busy, "Running", the streaming caret: periwinkle, the second brand hue. */
    val running = Color(0xFFA5B4FC)

    /** "Needs you": amber from the mark. */
    val needsYou = Color(0xFFFDBA0C)
    val warning = Color(0xFFFACC15)
    /** Lifted from #F87171 so error text clears 4.5:1 on the gray planes. */
    val danger = Color(0xFFFC8888)
    val success = Color(0xFF34D399)
    val merged = Color(0xFFA78BFA)
    val link = Color(0xFF7CB7FF)

    /**
     * Primary actions ("Start pairing", send, **+**, Merge): one flat amber
     * plate with Ink on it, as on the desktop (`Theme::primary_plate`); never a
     * gradient.
     */
    val plate = Color(0xFFFF9F23)

    /** The plate while pressed (`Theme::primary_plate_pressed`, HSL lightness −8%). */
    val platePressed = Color(0xFFF98C00)
    val onPlate = Color(0xFF0D0F3A)

    val claude = Color(0xFFD97757)

    /** Inline code: the text colour on a neutral wash (white at 7%), never the accent. */
    val codeWash = Color.White.copy(alpha = 0.07f)

    /** "Needs you" cards: the panel warmed toward amber (10%). */
    val requestFill = Color(0xFF433E38)
    val requestEdge = Color(0x38FDBA0C)

    val diffAddFill = Color(0x1F34D399)
    val diffDelFill = Color(0x1FFC8888)

    /** Diff text: added and removed lines tinted toward their fill, hunk headers quiet. */
    val diffAddText = Color(0xFFC6F5E2)
    val diffDelText = Color(0xFFFFD6D6)
    val diffHunkText = Color(0xFF9A9AB4)
    val diffHunkFill = Color.White.copy(alpha = 0.03f)

    /** The words that changed inside an edited line, over the line's fill. */
    val diffAddWord = Color(0x4234D399)
    val diffDelWord = Color(0x42FC8888)

    /** The bar at the leading edge of an added or removed line. */
    val diffAddBar = Color(0x8C34D399)
    val diffDelBar = Color(0x8CFC8888)

    /** Code blocks and a permission prompt's command: the panel darkened (black at 22%). */
    val codeBlock = Color.Black.copy(alpha = 0.22f)

    /** A tool step's output under the activity rail (black at 20%). */
    val toolOutput = Color.Black.copy(alpha = 0.2f)
}

/**
 * Stable project monogram colors (desktop: a hash of the repository id into
 * an eight-color palette).
 */
object ProjectPalette {
    val pairs = listOf(
        Color(0xFF4A3D78) to Color(0xFFD6CCFF),
        Color(0xFF1F5245) to Color(0xFFA6F3D8),
        Color(0xFF5A3418) to Color(0xFFFFCF9F),
        Color(0xFF1E4466) to Color(0xFFA8D4FF),
        Color(0xFF5E2440) to Color(0xFFFFB3D4),
        Color(0xFF4D4A1A) to Color(0xFFF2EA9C),
        Color(0xFF3B3F46) to Color(0xFFD5DAE2),
        Color(0xFF24484D) to Color(0xFFA3EEF5),
    )

    /** FNV-1a over the UTF-8 bytes: stable across launches and with iOS. */
    fun index(key: String): Int {
        var hash = 2_166_136_261u
        for (byte in key.toByteArray(Charsets.UTF_8)) {
            hash = (hash xor byte.toUByte().toUInt()) * 16_777_619u
        }
        return (hash % pairs.size.toUInt()).toInt()
    }
}

object Metrics {
    val rowRadius = 16.dp
    val cardRadius = 18.dp
    val composerRadius = 22.dp
    val sheetRadius = 34.dp
    val minTarget = 44.dp

    /** Android's minimum touch target: what a small control's hit area grows to ([hitArea]). */
    val touchTarget = 48.dp
}

/**
 * Hanken Grotesk (UI) and JetBrains Mono NL (code), the desktop's default faces
 * (`crates/ui/assets/fonts`, docs/design/halterio-identity.md §3).
 */
object Fonts {
    var ui: FontFamily = FontFamily.SansSerif
        private set
    var mono: FontFamily = FontFamily.Monospace
        private set

    fun load(assets: AssetManager) {
        ui = FontFamily(
            Font("fonts/HankenGrotesk-Regular.ttf", assets, FontWeight.Normal),
            Font("fonts/HankenGrotesk-Italic.ttf", assets, FontWeight.Normal, FontStyle.Italic),
            Font("fonts/HankenGrotesk-Medium.ttf", assets, FontWeight.Medium),
            Font("fonts/HankenGrotesk-SemiBold.ttf", assets, FontWeight.SemiBold),
            Font("fonts/HankenGrotesk-Bold.ttf", assets, FontWeight.Bold),
        )
        mono = FontFamily(
            Font("fonts/JetBrainsMonoNL-Regular.ttf", assets, FontWeight.Normal),
            Font("fonts/JetBrainsMonoNL-Medium.ttf", assets, FontWeight.Medium),
        )
    }
}

fun ui(size: Float, weight: FontWeight = FontWeight.Normal) =
    TextStyle(fontFamily = Fonts.ui, fontSize = size.sp, fontWeight = weight)

fun uiMono(size: Float, weight: FontWeight = FontWeight.Normal) =
    TextStyle(fontFamily = Fonts.mono, fontSize = size.sp, fontWeight = if (weight == FontWeight.Normal) weight else FontWeight.Medium)

object Type {
    /** Screen titles on tab roots. */
    val largeTitle get() = ui(32f, FontWeight.Bold).copy(letterSpacing = (-0.6).sp)

    /** Session transcript body. */
    val chatBody get() = ui(16f)

    /** Row titles (sidebar spec §3.5, line 2). */
    val rowTitle get() = ui(16.5f, FontWeight.Medium)

    /** Row metadata (line 1). */
    val rowMeta get() = ui(13f, FontWeight.Medium)

    /** Branches, paths and commands (line 3). */
    val rowMono get() = uiMono(12.5f)

    /** Uppercase group headers. */
    val sectionLabel get() = ui(11.5f, FontWeight.SemiBold).copy(letterSpacing = 0.9.sp)
}
