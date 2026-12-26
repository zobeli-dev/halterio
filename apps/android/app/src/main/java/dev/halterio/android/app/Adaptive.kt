package dev.halterio.android.app

import kotlin.math.max
import kotlin.math.min

/**
 * Phones, tablets and unfolded phones (docs/design/mobile-app.md §3, "Tablets and
 * unfolded phones"). Plain numbers in dp, so the JVM tests cover every rule here.
 */
object Adaptive {
    /** Android's large-screen line: a display whose short side is narrower than this is a phone, kept portrait. */
    const val LARGE_SCREEN_DP = 600

    /** From this window width the tab's list becomes a sidebar beside the open screen (split view). */
    const val SPLIT_MIN_DP = 680f

    /** The sidebar: about a third of the window, between a small phone's width and a large one's. */
    const val SIDEBAR_MIN_DP = 320f
    const val SIDEBAR_MAX_DP = 400f
    const val SIDEBAR_FRACTION = 0.34f

    /** Transcript text and its composer stop growing here, centred in a wide pane (about 90 characters of body text). */
    const val READABLE_DP = 760f

    /** Settings pages, a computer's page and the New session composer: narrower than a transcript. */
    const val FORM_DP = 680f

    /** Whether the activity is held in portrait: on phones (folded ones too), never on a tablet or an unfolded phone. */
    fun locksPortrait(smallestDisplayWidthDp: Int): Boolean = smallestDisplayWidthDp < LARGE_SCREEN_DP

    sealed interface Layout {
        /** The phone's layout: one screen at a time, the floating tab bar on the tab roots. */
        data object Single : Layout

        /** The tab's root (with its tab bar) as a sidebar of [sidebarDp], its stack beside it. */
        data class Split(val sidebarDp: Float) : Layout
    }

    fun layout(windowWidthDp: Float): Layout {
        if (windowWidthDp < SPLIT_MIN_DP) return Layout.Single
        return Layout.Split((windowWidthDp * SIDEBAR_FRACTION).coerceIn(SIDEBAR_MIN_DP, SIDEBAR_MAX_DP))
    }

    /** The side padding that keeps content of at most [maxContentDp] centred in [paneWidthDp], never under [minInsetDp]. */
    fun inset(paneWidthDp: Float, minInsetDp: Float, maxContentDp: Float = READABLE_DP): Float =
        max(minInsetDp, (paneWidthDp - maxContentDp) / 2)

    /** A picker's dialog on a large screen: about this size. */
    const val PICKER_WIDTH_DP = 560f
    const val PICKER_HEIGHT_DP = 680f

    /** What a picker's dialog leaves free at each edge of a window too small for it. */
    const val PICKER_MARGIN_DP = 24f

    /**
     * How a choice that needs room (the model, the project, adding a project) is shown
     * (docs/design/mobile-app.md §4.5b): a page of its own on a phone, a dialog on a tablet.
     */
    sealed interface Picker {
        /** The whole screen. */
        data object Page : Picker

        /** Centred over the app, [widthDp] × [heightDp]. */
        data class Dialog(val widthDp: Float, val heightDp: Float) : Picker
    }

    /**
     * A window at least [LARGE_SCREEN_DP] wide gets the dialog, never wider or taller than the
     * window less its margins (a tablet's half of split screen, a short landscape window).
     */
    fun picker(windowWidthDp: Float, windowHeightDp: Float): Picker {
        if (windowWidthDp < LARGE_SCREEN_DP) return Picker.Page
        return Picker.Dialog(
            min(PICKER_WIDTH_DP, windowWidthDp - 2 * PICKER_MARGIN_DP),
            max(0f, min(PICKER_HEIGHT_DP, windowHeightDp - 2 * PICKER_MARGIN_DP)),
        )
    }

    /**
     * Back in a picker (the system's and its header's): the pages left after a pushed page
     * is popped, or null when the first page is on screen and the picker closes.
     */
    fun <R> pickerBack(pages: List<R>): List<R>? = if (pages.isEmpty()) null else pages.dropLast(1)

    /**
     * A row in a tab's list opened [route]. On a phone it's pushed (the list is only
     * on screen with nothing pushed). In split view the list is a sidebar: the row
     * replaces whatever the pane beside it shows, like picking a session on the desktop.
     */
    fun <R> select(stack: List<R>, route: R, split: Boolean): List<R> = if (split) listOf(route) else stack + route
}
