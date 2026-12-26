package dev.halterio.android

import dev.halterio.android.app.Adaptive
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** Tablets and unfolded phones (docs/design/mobile-app.md §3): which layout, how wide, what a list row opens. */
class AdaptiveTests {
    @Test fun phonesStayPortraitAndLargeScreensTurn() {
        // Pixel 6, a small phone, the Fold's outer screen.
        assertTrue(Adaptive.locksPortrait(411))
        assertTrue(Adaptive.locksPortrait(360))
        assertTrue(Adaptive.locksPortrait(599))
        // Pixel Tablet (800 dp short side), an unfolded Fold (~673 dp).
        assertFalse(Adaptive.locksPortrait(600))
        assertFalse(Adaptive.locksPortrait(673))
        assertFalse(Adaptive.locksPortrait(800))
    }

    @Test fun narrowWindowsKeepThePhoneLayout() {
        assertEquals(Adaptive.Layout.Single, Adaptive.layout(411f))
        // A tablet's half of split screen, an unfolded Fold held as a book.
        assertEquals(Adaptive.Layout.Single, Adaptive.layout(640f))
        assertEquals(Adaptive.Layout.Single, Adaptive.layout(679.9f))
    }

    @Test fun wideWindowsSplitWithASidebarBetweenAPhonesWidths() {
        // Pixel Tablet in landscape: the sidebar stops at 400.
        assertEquals(Adaptive.Layout.Split(400f), Adaptive.layout(1280f))
        // In portrait: a third of 800 is under the minimum, so 320.
        assertEquals(Adaptive.Layout.Split(320f), Adaptive.layout(800f))
        assertEquals(Adaptive.Layout.Split(320f), Adaptive.layout(680f))
        // Between the two, a third of the window.
        val middle = Adaptive.layout(1000f) as Adaptive.Layout.Split
        assertEquals(340f, middle.sidebarDp, 0.01f)
    }

    @Test fun readableContentIsCentredOnceThePaneOutgrowsIt() {
        // A phone: the screen's own padding.
        assertEquals(18f, Adaptive.inset(411f, 18f), 0f)
        // Exactly the readable width plus padding: still the padding.
        assertEquals(18f, Adaptive.inset(Adaptive.READABLE_DP + 36f, 18f), 0f)
        // The tablet's detail pane in landscape (1280 − 400): the text stays 760 wide.
        val pane = 880f
        val inset = Adaptive.inset(pane, 18f)
        assertEquals(60f, inset, 0f)
        assertEquals(Adaptive.READABLE_DP, pane - 2 * inset, 0f)
        assertEquals(100f, Adaptive.inset(880f, 16f, Adaptive.FORM_DP), 0f)
    }

    @Test fun aListRowPushesOnAPhoneAndReplacesTheDetailInSplitView() {
        val stack = listOf("thread:a", "pr:54")
        // Phone: the list is only on screen with nothing pushed, so this is a plain push.
        assertEquals(listOf("thread:b"), Adaptive.select(emptyList(), "thread:b", split = false))
        assertEquals(stack + "thread:b", Adaptive.select(stack, "thread:b", split = false))
        // Split: the sidebar's row replaces what the pane showed, however deep.
        assertEquals(listOf("thread:b"), Adaptive.select(stack, "thread:b", split = true))
    }

    @Test fun aPickerIsAPageOnAPhoneAndADialogOnATablet() {
        // Pixel 6 in portrait, and a phone turned on its side: still a page.
        assertEquals(Adaptive.Picker.Page, Adaptive.picker(411f, 914f))
        assertEquals(Adaptive.Picker.Page, Adaptive.picker(599.9f, 360f))
        // Pixel Tablet, both ways up: a dialog of its natural size.
        assertEquals(Adaptive.Picker.Dialog(560f, 680f), Adaptive.picker(1280f, 800f))
        assertEquals(Adaptive.Picker.Dialog(560f, 680f), Adaptive.picker(800f, 1280f))
        // The dialog starts where the large screen does, not where the split layout does.
        assertEquals(Adaptive.Picker.Dialog(552f, 680f), Adaptive.picker(600f, 900f))
    }

    @Test fun aPickersDialogStaysInsideTheWindow() {
        // Half of a split screen, a tablet with the keyboard up: never past the window less its margins.
        assertEquals(Adaptive.Picker.Dialog(560f, 452f), Adaptive.picker(1280f, 500f))
        assertEquals(Adaptive.Picker.Dialog(560f, 652f), Adaptive.picker(1280f, 700f))
        assertEquals(Adaptive.Picker.Dialog(552f, 652f), Adaptive.picker(600f, 700f))
        assertEquals(Adaptive.Picker.Dialog(560f, 0f), Adaptive.picker(700f, 40f))
        for (width in listOf(600f, 640f, 800f, 1280f)) for (height in listOf(300f, 700f, 1600f)) {
            val dialog = Adaptive.picker(width, height) as Adaptive.Picker.Dialog
            assertTrue(dialog.widthDp <= width - 2 * Adaptive.PICKER_MARGIN_DP)
            assertTrue(dialog.heightDp <= height - 2 * Adaptive.PICKER_MARGIN_DP)
            assertTrue(dialog.widthDp <= Adaptive.PICKER_WIDTH_DP && dialog.heightDp <= Adaptive.PICKER_HEIGHT_DP)
        }
    }

    @Test fun backPopsAPushedPageThenCloses() {
        assertEquals(listOf("add"), Adaptive.pickerBack(listOf("add", "folders")))
        assertEquals(emptyList<String>(), Adaptive.pickerBack(listOf("add")))
        // On the first page there is nothing to pop: the picker closes.
        assertNull(Adaptive.pickerBack(emptyList<String>()))
    }
}
