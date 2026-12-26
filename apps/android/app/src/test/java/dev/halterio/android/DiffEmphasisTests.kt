package dev.halterio.android

import dev.halterio.android.link.LiveMapping
import dev.halterio.android.model.DiffEmphasis
import dev.halterio.android.model.DiffFile
import dev.halterio.android.model.DiffLine
import dev.halterio.android.model.code
import dev.halterio.android.model.hunkParts
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** The changed words of an edited line, and the Changes sheet's words. */
class DiffEmphasisTests {
    private fun cut(text: String, ranges: List<IntRange>) = ranges.map { text.substring(it.first, it.last + 1) }

    @Test fun aOneWordChangeMarksThatWordOnBothSides() {
        val marks = DiffEmphasis.pair("const limit = 100;", "const limit = 50;")!!
        assertEquals(listOf("100"), cut("const limit = 100;", marks.old))
        assertEquals(listOf("50"), cut("const limit = 50;", marks.new))
    }

    @Test fun changedWordsWithOnlyASpaceBetweenReadAsOneMark() {
        val old = "/// GET /v1/audit returns the most recent audit events"
        val new = "/// GET /v1/audit returns one page of audit events"
        val marks = DiffEmphasis.pair(old, new)!!
        assertEquals(listOf("the most recent"), cut(old, marks.old))
        assertEquals(listOf("one page of"), cut(new, marks.new))
    }

    @Test fun anAddedArgumentShedsItsLeadingSpace() {
        val marks = DiffEmphasis.pair("call(a, b)", "call(a, b, c)")!!
        assertTrue(marks.old.isEmpty())
        assertEquals(listOf(", c"), cut("call(a, b, c)", marks.new))
    }

    @Test fun aReindentMarksTheWhitespace() {
        val marks = DiffEmphasis.pair("  return x;", "      return x;")!!
        assertEquals(listOf(0..5), marks.new)
    }

    @Test fun unrelatedEqualOrLongLinesGetNoMarks() {
        assertNull(DiffEmphasis.pair("same", "same"))
        assertNull(DiffEmphasis.pair("fn alpha() -> Result<()> {", "#[derive(Debug, Clone)]"))
        assertNull(DiffEmphasis.pair("}", "let total = sum(items);"))
        assertNull(DiffEmphasis.pair("x ".repeat(600), "y"))
    }

    @Test fun punctuationOnlyLinesCompareTheirMarks() {
        val marks = DiffEmphasis.pair("});", "}));")!!
        assertTrue(marks.old.isEmpty())
        assertEquals(")", cut("}));", marks.new).joinToString(""))
    }

    @Test fun removedLinesPairWithTheAddedLinesAfterThem() {
        val lines = listOf(
            DiffLine(DiffLine.Kind.Hunk, null, "@@ -1,4 +1,5 @@ fn page()"),
            DiffLine(DiffLine.Kind.Context, 1, " keep"),
            DiffLine(DiffLine.Kind.Removed, 2, "-let limit = 100;"),
            DiffLine(DiffLine.Kind.Removed, 3, "-let offset = 0;"),
            DiffLine(DiffLine.Kind.Added, 2, "+let limit = 50;"),
            DiffLine(DiffLine.Kind.Added, 3, "+let offset = 10;"),
            DiffLine(DiffLine.Kind.Added, 4, "+let extra = true;"),
        )
        val marks = DiffEmphasis.ranges(lines)
        assertEquals(setOf(2, 3, 4, 5), marks.keys)
        assertEquals(listOf("100"), cut(lines[2].code, marks.getValue(2)))
        assertEquals(listOf("10"), cut(lines[5].code, marks.getValue(5)))
        // A lone addition stays plain.
        assertTrue(DiffEmphasis.ranges(listOf(DiffLine(DiffLine.Kind.Added, 1, "+new"))).isEmpty())
    }

    @Test fun aLineLosesItsMarkerAndAHunkHeaderSplits() {
        assertEquals("  let a = 1", DiffLine(DiffLine.Kind.Added, 1, "+  let a = 1").code)
        assertEquals("", DiffLine(DiffLine.Kind.Context, 1, " ").code)
        assertEquals(
            "@@ -18,9 +18,14 @@" to "export async function request",
            DiffLine(DiffLine.Kind.Hunk, null, "@@ -18,9 +18,14 @@ export async function request").hunkParts,
        )
        assertEquals("@@ -0,0 +1,58 @@" to "", DiffLine(DiffLine.Kind.Hunk, null, "@@ -0,0 +1,58 @@").hunkParts)
    }

    @Test fun thePatchSaysWhichFilesAreNewDeletedOrRenamed() {
        val patch = listOf(
            "diff --git a/new.ts b/new.ts", "new file mode 100644", "index 0000000..1", "--- /dev/null", "+++ b/new.ts", "@@ -0,0 +1 @@", "+hello",
            "diff --git a/gone.ts b/gone.ts", "deleted file mode 100644", "index 1..0000000", "--- a/gone.ts", "+++ /dev/null", "@@ -1 +0,0 @@", "-bye",
            "diff --git a/old.ts b/moved.ts", "similarity index 100%", "rename from old.ts", "rename to moved.ts",
            "diff --git a/edit.ts b/edit.ts", "index 1..2 100644", "--- a/edit.ts", "+++ b/edit.ts", "@@ -1 +1 @@", "-a", "+b",
        ).joinToString("\n")
        val files = LiveMapping.diffFiles(patch, emptyList())
        assertEquals(
            listOf(DiffFile.Status.Added, DiffFile.Status.Deleted, DiffFile.Status.Renamed, DiffFile.Status.Modified),
            files.map { it.status },
        )
        assertEquals(listOf("New", "Deleted", "Renamed", null), files.map { it.status.word })
        assertEquals(listOf(DiffLine.Kind.Hunk, DiffLine.Kind.Added), files[0].lines.map { it.kind })
    }
}
