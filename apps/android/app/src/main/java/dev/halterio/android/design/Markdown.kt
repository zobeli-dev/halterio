package dev.halterio.android.design

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.CheckBox
import androidx.compose.material.icons.rounded.CheckBoxOutlineBlank
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/**
 * GitHub-flavored markdown, block level: headings, paragraphs, bullet,
 * numbered and task lists, quotes, fenced code, tables and rules. Inline
 * styling (code, bold, italics, strikethrough, links) goes through [MarkdownInline].
 */
@Composable
fun MarkdownBlocks(text: String, bodySize: Float = 15.5f, modifier: Modifier = Modifier) {
    val blocks = remember(text) { MarkdownParser.parse(text) }
    SelectionContainer(modifier) {
        Column(verticalArrangement = Arrangement.spacedBy(10.dp), modifier = Modifier.fillMaxWidth()) {
            for (block in blocks) Block(block, bodySize)
        }
    }
}

@Composable
private fun Block(block: MarkdownParser.Block, bodySize: Float) {
    when (block) {
        is MarkdownParser.Block.Heading -> Text(
            MarkdownInline.parse(block.text, bodySize - 2),
            style = ui(if (block.level == 1) 21f else if (block.level == 2) 18.5f else 16f, FontWeight.SemiBold),
            color = Palette.text,
            modifier = Modifier.padding(top = if (block.level <= 2) 6.dp else 2.dp),
        )
        is MarkdownParser.Block.Paragraph -> Inline(block.text, bodySize)
        is MarkdownParser.Block.Item -> Row(
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.padding(start = (block.depth * 16).dp),
        ) {
            when (val marker = block.marker) {
                MarkdownParser.Marker.Bullet -> Text("•", style = ui(bodySize), color = Palette.muted)
                // A fixed column so items 1–9 line up.
                is MarkdownParser.Marker.Number -> Text(
                    "${marker.n}.", style = ui(bodySize), color = Palette.muted,
                    modifier = Modifier.widthIn(min = (bodySize * 1.1f).dp),
                )
                is MarkdownParser.Marker.Task -> Icon(
                    if (marker.done) Icons.Rounded.CheckBox else Icons.Rounded.CheckBoxOutlineBlank, null,
                    tint = if (marker.done) Palette.success else Palette.faint,
                    modifier = Modifier.padding(top = 2.dp).size((bodySize + 2).dp),
                )
            }
            Inline(block.text, bodySize)
        }
        is MarkdownParser.Block.Quote -> Row(Modifier.height(IntrinsicSize.Min)) {
            Box(Modifier.width(3.dp).fillMaxHeight().background(Palette.selected))
            Box(Modifier.padding(start = 12.dp)) { Inline(block.text, bodySize, Palette.muted) }
        }
        is MarkdownParser.Block.Code -> {
            val shape = RoundedCornerShape(10.dp)
            Box(
                Modifier.fillMaxWidth().background(Palette.codeBlock, shape).border(1.dp, Palette.hairline, shape)
                    .horizontalScroll(rememberScrollState()),
            ) {
                Text(block.text, style = uiMono(12.5f), color = Palette.text, softWrap = false, modifier = Modifier.padding(12.dp))
            }
        }
        MarkdownParser.Block.Rule -> Box(Modifier.fillMaxWidth().height(1.dp).background(Palette.hairline))
        is MarkdownParser.Block.Table -> MarkdownTable(block, bodySize - 1.5f)
    }
}

/**
 * A GFM table: columns as wide as their widest cell up to a cap, longer
 * cells wrap, and a table wider than the screen scrolls sideways.
 */
@Composable
private fun MarkdownTable(table: MarkdownParser.Block.Table, bodySize: Float) {
    val columns = table.header.size
    val all = listOf(table.header) + table.rows
    val shape = RoundedCornerShape(10.dp)
    Box(Modifier.fillMaxWidth().horizontalScroll(rememberScrollState())) {
        TableLayout(
            columns,
            maxColumnWidth = 260.dp,
            modifier = Modifier.clip(shape).border(1.dp, Palette.edge, shape),
        ) {
            all.forEachIndexed { r, row ->
                row.forEachIndexed { c, text ->
                    val header = r == 0
                    val lastRow = r == all.size - 1
                    val lastColumn = c == columns - 1
                    val align = table.align.getOrElse(c) { MarkdownParser.Align.Leading }
                    Box(
                        Modifier
                            .background(if (header) Palette.codeWash else Color.Transparent)
                            .drawBehind {
                                val px = 1.dp.toPx()
                                if (!lastRow) {
                                    drawRect(if (header) Palette.edge else Palette.hairline, Offset(0f, size.height - px), Size(size.width, px))
                                }
                                if (!lastColumn) drawRect(Palette.hairline, Offset(size.width - px, 0f), Size(px, size.height))
                            }
                            .padding(horizontal = 10.dp, vertical = 7.dp),
                        contentAlignment = when (align) {
                            MarkdownParser.Align.Leading -> Alignment.TopStart
                            MarkdownParser.Align.Center -> Alignment.TopCenter
                            MarkdownParser.Align.Trailing -> Alignment.TopEnd
                        },
                    ) {
                        Text(
                            MarkdownInline.parse(text, bodySize - 2),
                            style = ui(bodySize, if (header) FontWeight.SemiBold else FontWeight.Normal)
                                .copy(lineHeight = (bodySize * 1.35f).sp),
                            color = Palette.text,
                            textAlign = when (align) {
                                MarkdownParser.Align.Leading -> TextAlign.Start
                                MarkdownParser.Align.Center -> TextAlign.Center
                                MarkdownParser.Align.Trailing -> TextAlign.End
                            },
                        )
                    }
                }
            }
        }
    }
}

/**
 * Cells in row order: each column takes its widest cell's natural width
 * (capped), each row its tallest cell's height at those widths.
 */
@Composable
private fun TableLayout(columns: Int, maxColumnWidth: Dp, modifier: Modifier, content: @Composable () -> Unit) {
    Layout(content, modifier) { measurables, _ ->
        val cap = maxColumnWidth.roundToPx()
        val widths = IntArray(columns)
        measurables.forEachIndexed { i, m ->
            widths[i % columns] = maxOf(widths[i % columns], minOf(m.maxIntrinsicWidth(Constraints.Infinity), cap))
        }
        val heights = IntArray((measurables.size + columns - 1) / columns)
        measurables.forEachIndexed { i, m ->
            heights[i / columns] = maxOf(heights[i / columns], m.minIntrinsicHeight(widths[i % columns]))
        }
        val placeables = measurables.mapIndexed { i, m ->
            m.measure(Constraints.fixed(widths[i % columns], heights[i / columns]))
        }
        layout(widths.sum(), heights.sum()) {
            var y = 0
            for (r in heights.indices) {
                var x = 0
                for (c in 0 until columns) {
                    val placeable = placeables.getOrNull(r * columns + c) ?: break
                    placeable.place(x, y)
                    x += widths[c]
                }
                y += heights[r]
            }
        }
    }
}

@Composable
private fun Inline(text: String, bodySize: Float, color: Color = Palette.text) {
    Text(
        MarkdownInline.parse(text, bodySize - 2),
        style = ui(bodySize).copy(lineHeight = (bodySize * 1.4f).sp),
        color = color,
        modifier = Modifier.fillMaxWidth(),
    )
}

/** Block parsing, separate from the views so it's tested on the JVM. */
object MarkdownParser {
    sealed interface Marker {
        data object Bullet : Marker
        data class Number(val n: Int) : Marker
        data class Task(val done: Boolean) : Marker
    }

    enum class Align { Leading, Center, Trailing }

    sealed interface Block {
        data class Heading(val level: Int, val text: String) : Block
        data class Paragraph(val text: String) : Block
        data class Item(val marker: Marker, val text: String, val depth: Int) : Block
        data class Quote(val text: String) : Block
        data class Code(val text: String) : Block
        data object Rule : Block
        /** A GFM table. Every row has as many cells as [header]. */
        data class Table(val header: List<String>, val align: List<Align>, val rows: List<List<String>>) : Block
    }

    fun parse(text: String): List<Block> {
        val blocks = mutableListOf<Block>()
        val paragraph = mutableListOf<String>()
        val quote = mutableListOf<String>()
        var code: MutableList<String>? = null
        // The fence that opened `code`: ``` or ~~~.
        var fence = ""
        // The previous line was a list item's, so a plain line continues it.
        var inItem = false

        fun flush() {
            if (paragraph.isNotEmpty()) blocks += Block.Paragraph(paragraph.joinToString(" "))
            if (quote.isNotEmpty()) blocks += Block.Quote(quote.joinToString(" "))
            paragraph.clear()
            quote.clear()
        }

        val lines = text.replace("\r\n", "\n").split("\n")
        var index = 0
        while (index < lines.size) {
            val raw = lines[index]
            index++
            val trimmed = raw.trim(' ', '\t')
            val open = code
            if (open != null) {
                if (trimmed.startsWith(fence)) {
                    blocks += Block.Code(open.joinToString("\n"))
                    code = null
                } else {
                    open += raw
                }
                continue
            }
            if (trimmed.startsWith("```") || trimmed.startsWith("~~~")) {
                flush()
                inItem = false
                fence = trimmed.take(3)
                code = mutableListOf()
                continue
            }
            if (trimmed.isEmpty()) {
                flush()
                inItem = false
                continue
            }
            val heading = heading(trimmed)
            if (heading != null) {
                flush()
                inItem = false
                blocks += heading
                continue
            }
            if (trimmed == "---" || trimmed == "***" || trimmed == "___") {
                flush()
                inItem = false
                blocks += Block.Rule
                continue
            }
            if (trimmed.startsWith(">")) {
                if (paragraph.isNotEmpty()) flush()
                inItem = false
                quote += trimmed.drop(1).trim(' ', '\t')
                continue
            }
            // A table: a row of cells, then a delimiter row with as many cells.
            val align = if ('|' in trimmed && index < lines.size) tableDelimiter(lines[index]) else null
            if (align != null) {
                val header = tableCells(trimmed)
                if (header.size == align.size) {
                    flush()
                    inItem = false
                    index++
                    val rows = mutableListOf<List<String>>()
                    while (index < lines.size) {
                        val row = lines[index].trim(' ', '\t')
                        if ('|' !in row) break
                        val cells = tableCells(row)
                        rows += cells.take(header.size) + List(maxOf(0, header.size - cells.size)) { "" }
                        index++
                    }
                    blocks += Block.Table(header, align, rows)
                    continue
                }
            }
            val depth = raw.takeWhile { it == ' ' }.length / 2
            val item = listItem(trimmed)
            if (item != null) {
                flush()
                inItem = true
                blocks += Block.Item(item.first, item.second, depth)
                continue
            }
            // A wrapped list item: its next line, indented or not.
            val last = blocks.lastOrNull()
            if (inItem && paragraph.isEmpty() && quote.isEmpty() && last is Block.Item) {
                blocks[blocks.size - 1] = last.copy(text = last.text + " " + trimmed)
                continue
            }
            if (quote.isNotEmpty()) flush()
            paragraph += trimmed
        }
        code?.let { blocks += Block.Code(it.joinToString("\n")) }
        flush()
        return blocks
    }

    /** `## Title` and `## Title ##`. */
    private fun heading(line: String): Block.Heading? {
        val hashes = line.takeWhile { it == '#' }.length
        if (hashes !in 1..6 || line.getOrNull(hashes) != ' ') return null
        var title = line.drop(hashes).trim(' ', '\t')
        if (title.endsWith("#")) {
            val stripped = title.trimEnd('#')
            if (stripped.isEmpty() || stripped.endsWith(" ")) title = stripped.trim(' ', '\t')
        }
        return Block.Heading(hashes, title)
    }

    private fun listItem(line: String): Pair<Marker, String>? {
        for (bullet in listOf("- ", "* ", "+ ")) {
            if (!line.startsWith(bullet)) continue
            val rest = line.drop(2)
            if (rest.startsWith("[ ] ")) return Marker.Task(false) to rest.drop(4)
            if (rest.lowercase().startsWith("[x] ")) return Marker.Task(true) to rest.drop(4)
            return Marker.Bullet to rest
        }
        val digits = line.takeWhile { it.isDigit() }
        val after = line.drop(digits.length)
        if (digits.isNotEmpty() && digits.length <= 3 && (after.startsWith(". ") || after.startsWith(") "))) {
            return Marker.Number(digits.toInt()) to line.drop(digits.length + 2)
        }
        return null
    }

    /** `|---|:--:|--:|` gives each column's alignment; anything else is null. */
    fun tableDelimiter(line: String): List<Align>? {
        val trimmed = line.trim(' ', '\t')
        if ('|' !in trimmed) return null
        val aligns = tableCells(trimmed).map { cell ->
            val left = cell.startsWith(":")
            val right = cell.endsWith(":") && cell.length > 1
            val dashes = cell.drop(if (left) 1 else 0).dropLast(if (right) 1 else 0)
            if (dashes.isEmpty() || dashes.any { it != '-' }) return null
            if (left && right) Align.Center else if (right) Align.Trailing else Align.Leading
        }
        return aligns.ifEmpty { null }
    }

    /** A row's cells: outer pipes dropped, split on unescaped pipes, `\|` kept as `|`. */
    fun tableCells(line: String): List<String> {
        var body = line.trim(' ', '\t')
        if (body.startsWith("|")) body = body.drop(1)
        if (body.endsWith("|") && !body.endsWith("\\|")) body = body.dropLast(1)
        val cells = mutableListOf<String>()
        val cell = StringBuilder()
        var escaped = false
        for (c in body) {
            when {
                escaped -> {
                    if (c != '|') cell.append('\\')
                    cell.append(c)
                    escaped = false
                }
                c == '\\' -> escaped = true
                c == '|' -> {
                    cells += cell.toString().trim(' ', '\t')
                    cell.clear()
                }
                else -> cell.append(c)
            }
        }
        if (escaped) cell.append('\\')
        cells += cell.toString().trim(' ', '\t')
        return cells
    }
}

/** Inline markdown: `code`, **bold**, *italic* / _italic_, ~~strikethrough~~, [links](https://…). */
object MarkdownInline {
    fun parse(text: String, codeSize: Float = 14f): AnnotatedString = buildAnnotatedString {
        var i = 0
        val plain = StringBuilder()
        fun flushPlain() {
            if (plain.isNotEmpty()) append(plain.toString()).also { plain.clear() }
        }
        while (i < text.length) {
            val c = text[i]
            if (c == '\\' && i + 1 < text.length && text[i + 1] in "\\`*_[]()#+-.!") {
                plain.append(text[i + 1]); i += 2; continue
            }
            if (c == '`') {
                val end = text.indexOf('`', i + 1)
                if (end > i) {
                    flushPlain()
                    withStyle(SpanStyle(fontFamily = Fonts.mono, fontWeight = FontWeight.Medium, fontSize = codeSize.sp, background = Palette.codeWash)) {
                        append(text.substring(i + 1, end))
                    }
                    i = end + 1
                    continue
                }
            }
            if ((c == '*' || c == '_') && text.startsWith("$c$c", i)) {
                val end = text.indexOf("$c$c", i + 2)
                if (end > i + 2) {
                    flushPlain()
                    withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { append(parse(text.substring(i + 2, end), codeSize)) }
                    i = end + 2
                    continue
                }
            }
            if (c == '~' && text.startsWith("~~", i)) {
                val end = text.indexOf("~~", i + 2)
                if (end > i + 2) {
                    flushPlain()
                    withStyle(SpanStyle(textDecoration = TextDecoration.LineThrough)) { append(parse(text.substring(i + 2, end), codeSize)) }
                    i = end + 2
                    continue
                }
            }
            if ((c == '*' || c == '_') && i + 1 < text.length && !text[i + 1].isWhitespace() &&
                (c == '*' || i == 0 || !text[i - 1].isLetterOrDigit())
            ) {
                val end = text.indexOf(c, i + 1)
                if (end > i + 1 && !text[end - 1].isWhitespace() && (c == '*' || end + 1 >= text.length || !text[end + 1].isLetterOrDigit())) {
                    flushPlain()
                    withStyle(SpanStyle(fontStyle = FontStyle.Italic)) { append(parse(text.substring(i + 1, end), codeSize)) }
                    i = end + 1
                    continue
                }
            }
            if (c == '[') {
                val close = text.indexOf(']', i + 1)
                if (close > i && close + 1 < text.length && text[close + 1] == '(') {
                    val end = text.indexOf(')', close + 2)
                    val url = if (end > close) text.substring(close + 2, end) else ""
                    if (end > close && (url.startsWith("https://") || url.startsWith("http://"))) {
                        flushPlain()
                        withLink(LinkAnnotation.Url(url, TextLinkStyles(SpanStyle(color = Palette.link)))) {
                            append(parse(text.substring(i + 1, close), codeSize))
                        }
                        i = end + 1
                        continue
                    }
                }
            }
            plain.append(c)
            i++
        }
        flushPlain()
    }
}
