package dev.halterio.android.model

/**
 * The words that changed inside an edited line, so a removed line and the added line that
 * replaced it show what differs. The desktop's rules (`crates/ui/src/changes/emphasis.rs`):
 * lines pair index for index inside a run of removals followed by additions, and two lines
 * with too little in common are left alone.
 */
object DiffEmphasis {
    /** Longer lines are minified code or data: not worth the work. */
    const val MAX_LINE_LENGTH = 1_000

    /** Line pairs looked at in one file. */
    const val MAX_PAIRS = 400

    /** The share of the shorter line's words both lines must have in common. */
    const val MIN_SHARED = 0.5

    /** Token pairs compared for one line pair. */
    private const val MAX_CELLS = 60_000

    /** The changed ranges of an old line and of the line that replaced it, as offsets into each. */
    data class Marks(val old: List<IntRange>, val new: List<IntRange>)

    /**
     * The changed ranges of each row of [lines], by row index. Offsets count into the row's
     * [DiffLine.code]. Rows with nothing to mark have no entry.
     */
    fun ranges(lines: List<DiffLine>): Map<Int, List<IntRange>> {
        val out = mutableMapOf<Int, List<IntRange>>()
        var pairs = 0
        var index = 0
        while (index < lines.size) {
            if (lines[index].kind != DiffLine.Kind.Removed) {
                index++
                continue
            }
            val removedStart = index
            while (index < lines.size && lines[index].kind == DiffLine.Kind.Removed) index++
            val addedStart = index
            while (index < lines.size && lines[index].kind == DiffLine.Kind.Added) index++
            for (offset in 0 until minOf(addedStart - removedStart, index - addedStart)) {
                if (pairs >= MAX_PAIRS) return out
                pairs++
                val marks = pair(lines[removedStart + offset].code, lines[addedStart + offset].code) ?: continue
                if (marks.old.isNotEmpty()) out[removedStart + offset] = marks.old
                if (marks.new.isNotEmpty()) out[addedStart + offset] = marks.new
            }
        }
        return out
    }

    /**
     * What changed between an old line and the line that replaced it. Null when they are
     * equal, too long, or share too little for marks to say anything.
     */
    fun pair(old: String, new: String): Marks? {
        if (old == new || old.length > MAX_LINE_LENGTH || new.length > MAX_LINE_LENGTH) return null
        val left = tokens(old)
        val right = tokens(new)
        if (left.isEmpty() || right.isEmpty() || left.size * right.size > MAX_CELLS) return null
        fun same(i: Int, j: Int): Boolean {
            val x = left[i].range
            val y = right[j].range
            val length = x.last - x.first + 1
            return length == y.last - y.first + 1 && old.regionMatches(x.first, new, y.first, length)
        }

        // Longest common subsequence of the two token lists, filled from the end so the
        // walk below reads forward.
        val width = right.size + 1
        val table = IntArray((left.size + 1) * width)
        for (i in left.indices.reversed()) {
            for (j in right.indices.reversed()) {
                table[i * width + j] = if (same(i, j)) table[(i + 1) * width + j + 1] + 1
                else maxOf(table[(i + 1) * width + j], table[i * width + j + 1])
            }
        }
        var sharedWords = 0
        var sharedSolid = 0
        val oldRanges = mutableListOf<IntRange>()
        val newRanges = mutableListOf<IntRange>()
        var i = 0
        var j = 0
        while (i < left.size && j < right.size) {
            when {
                same(i, j) -> {
                    if (left[i].kind == TokenKind.Word) sharedWords++
                    if (left[i].kind != TokenKind.Space) sharedSolid++
                    i++
                    j++
                }
                table[(i + 1) * width + j] >= table[i * width + j + 1] -> oldRanges += left[i++].range
                else -> newRanges += right[j++].range
            }
        }
        while (i < left.size) oldRanges += left[i++].range
        while (j < right.size) newRanges += right[j++].range

        // Unrelated lines: marking nearly everything is noise.
        val leftWords = left.count { it.kind == TokenKind.Word }
        val rightWords = right.count { it.kind == TokenKind.Word }
        if (leftWords == 0 && rightWords == 0) {
            val solid = minOf(left.count { it.kind != TokenKind.Space }, right.count { it.kind != TokenKind.Space })
            if (solid == 0 || sharedSolid.toDouble() / solid < MIN_SHARED) return null
        } else {
            val shorter = minOf(leftWords, rightWords)
            if (shorter == 0 || sharedWords.toDouble() / shorter < MIN_SHARED) return null
        }
        return Marks(joined(old, oldRanges), joined(new, newRanges))
    }

    private enum class TokenKind { Word, Space, Mark }

    private class Token(val kind: TokenKind, val range: IntRange)

    /** Words (letters, digits, `_`), runs of whitespace, and every other character on its own. */
    private fun tokens(text: String): List<Token> {
        val out = mutableListOf<Token>()
        var at = 0
        while (at < text.length) {
            val kind = kindOf(text[at])
            var end = at + 1
            if (kind != TokenKind.Mark) {
                while (end < text.length && kindOf(text[end]) == kind) end++
            }
            out += Token(kind, at until end)
            at = end
        }
        return out
    }

    // A surrogate half counts as a word character, so an emoji is never cut in two.
    private fun kindOf(c: Char): TokenKind = when {
        c.isWhitespace() -> TokenKind.Space
        c.isLetterOrDigit() || c == '_' || c.isSurrogate() -> TokenKind.Word
        else -> TokenKind.Mark
    }

    /**
     * Two changed words with only whitespace between them read as one mark, and a mark sheds
     * whitespace at its ends unless whitespace is all that changed (a re-indent).
     */
    private fun joined(text: String, ranges: List<IntRange>): List<IntRange> {
        val out = mutableListOf<IntRange>()
        for (range in ranges) {
            val last = out.lastOrNull()
            if (last != null && text.substring(last.last + 1, range.first).isBlank()) {
                out[out.size - 1] = last.first..range.last
            } else {
                out += range
            }
        }
        return out.map { range ->
            if (text.substring(range.first, range.last + 1).isBlank()) return@map range
            var lower = range.first
            var upper = range.last
            while (text[lower].isWhitespace()) lower++
            while (text[upper].isWhitespace()) upper--
            lower..upper
        }
    }
}

/** The line without its `+`, `-` or space marker. A hunk header is its own text. */
val DiffLine.code: String get() = if (kind == DiffLine.Kind.Hunk) text else text.drop(1)

/**
 * A hunk header as its range and what git names for it (a function, a heading):
 * `@@ -12,7 +12,9 @@ fn page()` → (`@@ -12,7 +12,9 @@`, `fn page()`).
 */
val DiffLine.hunkParts: Pair<String, String>
    get() {
        val close = if (text.startsWith("@@")) text.indexOf("@@", 2) else -1
        return if (close < 0) text to "" else text.substring(0, close + 2) to text.substring(close + 2).trim()
    }
