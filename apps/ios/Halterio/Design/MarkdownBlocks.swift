import SwiftUI

/// GitHub-flavored markdown, block level: headings, paragraphs, bullet,
/// numbered and task lists, quotes, fenced code, tables and rules. Inline styling
/// (code, bold, links) goes through `MarkdownText.attributed`.
struct MarkdownBlocks: View {
    var text: String
    var bodySize: CGFloat = 15.5

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            ForEach(Array(MarkdownCache.blocks(text).enumerated()), id: \.offset) { _, block in
                view(for: block)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .textSelection(.enabled)
        // MB-4: a link in an agent's or a computer's text opens only over http(s).
        .environment(\.openURL, SafeLinks.webLinksOnly)
    }

    @ViewBuilder
    private func view(for block: MarkdownParser.Block) -> some View {
        switch block {
        case let .heading(level, text):
            Text(MarkdownText.attributed(text))
                .font(.ui(level == 1 ? 21 : level == 2 ? 18.5 : 16, .semibold))
                .foregroundStyle(Palette.text)
                .padding(.top, level <= 2 ? 6 : 2)
        case let .paragraph(text):
            inline(text)
        case let .item(marker, text, depth):
            HStack(alignment: .firstTextBaseline, spacing: 8) {
                switch marker {
                case .bullet:
                    Text("•").foregroundStyle(Palette.muted)
                case let .number(n):
                    Text("\(n).").foregroundStyle(Palette.muted).monospacedDigit()
                case let .task(done):
                    Image(systemName: done ? "checkmark.square.fill" : "square")
                        .foregroundStyle(done ? Palette.success : Palette.faint)
                        .font(.system(size: bodySize - 1))
                }
                inline(text)
            }
            .font(.ui(bodySize))
            .padding(.leading, CGFloat(depth) * 16)
        case let .quote(text):
            inline(text)
                .foregroundStyle(Palette.muted)
                .padding(.leading, 12)
                .overlay(alignment: .leading) { Rectangle().fill(Palette.selected).frame(width: 3) }
        case let .code(text):
            ScrollView(.horizontal, showsIndicators: false) {
                Text(text)
                    .font(.uiMono(12.5))
                    .foregroundStyle(Palette.text)
                    .padding(12)
            }
            .background(Palette.codeBlock, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.hairline))
        case .rule:
            Rectangle().fill(Palette.hairline).frame(height: 1)
        case let .table(header, align, rows):
            MarkdownTable(header: header, align: align, rows: rows, bodySize: bodySize - 1.5)
        }
    }

    private func inline(_ text: String) -> some View {
        Text(MarkdownText.attributed(text, codeSize: bodySize - 2))
            .font(.ui(bodySize))
            .foregroundStyle(Palette.text)
            .lineSpacing(4)
            .tint(Color(hex: 0x7CB7FF))
            .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A GFM table: columns as wide as their widest cell up to a cap, longer
/// cells wrap, and a table wider than the screen scrolls sideways.
private struct MarkdownTable: View {
    var header: [String]
    var align: [MarkdownParser.Align]
    var rows: [[String]]
    var bodySize: CGFloat

    var body: some View {
        let columns = header.count
        let all = [header] + rows
        ScrollView(.horizontal, showsIndicators: false) {
            TableLayout(columns: columns, maxColumnWidth: 260) {
                ForEach(Array(all.enumerated()), id: \.offset) { r, row in
                    ForEach(Array(row.enumerated()), id: \.offset) { c, text in
                        cell(text, column: c, header: r == 0, lastRow: r == all.count - 1, lastColumn: c == columns - 1)
                    }
                }
            }
            .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
            .overlay(RoundedRectangle(cornerRadius: 10, style: .continuous).strokeBorder(Palette.edge))
        }
    }

    private func cell(_ text: String, column: Int, header: Bool, lastRow: Bool, lastColumn: Bool) -> some View {
        let alignment = align.indices.contains(column) ? align[column] : .leading
        return Text(MarkdownText.attributed(text, codeSize: bodySize - 2))
            .font(.ui(bodySize, header ? .semibold : .regular))
            .foregroundStyle(Palette.text)
            .multilineTextAlignment(alignment == .center ? .center : alignment == .trailing ? .trailing : .leading)
            .tint(Color(hex: 0x7CB7FF))
            .padding(.horizontal, 10)
            .padding(.vertical, 7)
            .frame(
                maxWidth: .infinity, maxHeight: .infinity,
                alignment: alignment == .center ? .center : alignment == .trailing ? .trailing : .leading
            )
            .background(header ? Palette.codeWash : Color.clear)
            .overlay(alignment: .bottom) {
                if !lastRow { Rectangle().fill(header ? Palette.edge : Palette.hairline).frame(height: 1) }
            }
            .overlay(alignment: .trailing) {
                if !lastColumn { Rectangle().fill(Palette.hairline).frame(width: 1) }
            }
    }
}

/// Cells in row order: each column takes its widest cell's natural width
/// (capped), each row its tallest cell's height at those widths.
private struct TableLayout: Layout {
    var columns: Int
    var maxColumnWidth: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let (widths, heights) = measure(subviews)
        return CGSize(width: widths.reduce(0, +), height: heights.reduce(0, +))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let (widths, heights) = measure(subviews)
        var y = bounds.minY
        for row in heights.indices {
            var x = bounds.minX
            for column in 0..<columns {
                let index = row * columns + column
                guard index < subviews.count else { break }
                subviews[index].place(
                    at: CGPoint(x: x, y: y),
                    proposal: ProposedViewSize(width: widths[column], height: heights[row])
                )
                x += widths[column]
            }
            y += heights[row]
        }
    }

    private func measure(_ subviews: Subviews) -> ([CGFloat], [CGFloat]) {
        guard columns > 0 else { return ([], []) }
        var widths = Array(repeating: CGFloat(0), count: columns)
        for (index, view) in subviews.enumerated() {
            let natural = view.sizeThatFits(.unspecified).width
            widths[index % columns] = max(widths[index % columns], min(natural.rounded(.up), maxColumnWidth))
        }
        var heights = Array(repeating: CGFloat(0), count: (subviews.count + columns - 1) / columns)
        for (index, view) in subviews.enumerated() {
            let height = view.sizeThatFits(ProposedViewSize(width: widths[index % columns], height: nil)).height
            heights[index / columns] = max(heights[index / columns], height.rounded(.up))
        }
        return (widths, heights)
    }
}

/// Parsed markdown by its text: a transcript's rows render again on every
/// streamed frame and scroll, and parsing (blocks, then each block's inline
/// `AttributedString`) is the costly part. A streaming reply's text changes,
/// so its new text parses once per frame; finished rows parse once.
enum MarkdownCache {
    private final class Box<Value>: @unchecked Sendable {
        let value: Value
        init(_ value: Value) { self.value = value }
    }

    nonisolated(unsafe) private static let blockCache: NSCache<NSString, Box<[MarkdownParser.Block]>> = {
        let cache = NSCache<NSString, Box<[MarkdownParser.Block]>>()
        cache.countLimit = 400
        return cache
    }()

    nonisolated(unsafe) private static let inlineCache: NSCache<NSString, Box<AttributedString>> = {
        let cache = NSCache<NSString, Box<AttributedString>>()
        cache.countLimit = 2000
        return cache
    }()

    static func blocks(_ text: String) -> [MarkdownParser.Block] {
        let key = text as NSString
        if let hit = blockCache.object(forKey: key) { return hit.value }
        let blocks = MarkdownParser.parse(text)
        blockCache.setObject(Box(blocks), forKey: key)
        return blocks
    }

    static func attributed(_ text: String, codeSize: CGFloat, make: (String, CGFloat) -> AttributedString) -> AttributedString {
        let key = "\(codeSize)\u{0}\(text)" as NSString
        if let hit = inlineCache.object(forKey: key) { return hit.value }
        let value = make(text, codeSize)
        inlineCache.setObject(Box(value), forKey: key)
        return value
    }
}

/// Block parsing, separate from the view so it runs off the main actor.
enum MarkdownParser {
    enum Marker: Hashable { case bullet, number(Int), task(Bool) }

    enum Align: Hashable { case leading, center, trailing }

    enum Block: Hashable {
        case heading(Int, String)
        case paragraph(String)
        case item(Marker, String, depth: Int)
        case quote(String)
        case code(String)
        case rule
        /// A GFM table. Every row has as many cells as `header`.
        case table(header: [String], align: [Align], rows: [[String]])
    }

    static func parse(_ text: String) -> [Block] {
        var blocks: [Block] = []
        var paragraph: [String] = []
        var quote: [String] = []
        var code: [String]?
        /// The fence that opened `code`: ``` or ~~~.
        var fence = ""
        /// The previous line was a list item's, so a plain line continues it.
        var inItem = false

        func flush() {
            if !paragraph.isEmpty { blocks.append(.paragraph(paragraph.joined(separator: " "))) }
            if !quote.isEmpty { blocks.append(.quote(quote.joined(separator: " "))) }
            paragraph = []
            quote = []
        }

        let lines = text.replacingOccurrences(of: "\r\n", with: "\n").components(separatedBy: "\n")
        var index = 0
        while index < lines.count {
            let raw = lines[index]
            index += 1
            let trimmed = raw.trimmingCharacters(in: .whitespaces)
            if code != nil {
                if trimmed.hasPrefix(fence) {
                    blocks.append(.code(code!.joined(separator: "\n")))
                    code = nil
                } else {
                    code?.append(raw)
                }
                continue
            }
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                flush()
                inItem = false
                fence = String(trimmed.prefix(3))
                code = []
                continue
            }
            if trimmed.isEmpty {
                flush()
                inItem = false
                continue
            }
            if let heading = heading(trimmed) {
                flush()
                inItem = false
                blocks.append(.heading(heading.0, heading.1))
                continue
            }
            if trimmed == "---" || trimmed == "***" || trimmed == "___" {
                flush()
                inItem = false
                blocks.append(.rule)
                continue
            }
            if trimmed.hasPrefix(">") {
                if !paragraph.isEmpty { flush() }
                inItem = false
                quote.append(String(trimmed.dropFirst()).trimmingCharacters(in: .whitespaces))
                continue
            }
            // A table: a row of cells, then a delimiter row with as many cells.
            if trimmed.contains("|"), index < lines.count, let align = tableDelimiter(lines[index]) {
                let header = tableCells(trimmed)
                if header.count == align.count {
                    flush()
                    inItem = false
                    index += 1
                    var rows: [[String]] = []
                    while index < lines.count {
                        let row = lines[index].trimmingCharacters(in: .whitespaces)
                        guard row.contains("|") else { break }
                        let cells = tableCells(row)
                        rows.append(Array(cells.prefix(header.count)) + Array(repeating: "", count: max(0, header.count - cells.count)))
                        index += 1
                    }
                    blocks.append(.table(header: header, align: align, rows: rows))
                    continue
                }
            }
            let depth = (raw.prefix { $0 == " " }.count) / 2
            if let item = listItem(trimmed) {
                flush()
                inItem = true
                blocks.append(.item(item.0, item.1, depth: depth))
                continue
            }
            // A wrapped list item: its next line, indented or not.
            if inItem, paragraph.isEmpty, quote.isEmpty, case let .item(marker, text, depth)? = blocks.last {
                blocks[blocks.count - 1] = .item(marker, text + " " + trimmed, depth: depth)
                continue
            }
            if !quote.isEmpty { flush() }
            paragraph.append(trimmed)
        }
        if let open = code { blocks.append(.code(open.joined(separator: "\n"))) }
        flush()
        return blocks
    }

    /// `## Title` and `## Title ##`.
    private static func heading(_ line: String) -> (Int, String)? {
        let hashes = line.prefix { $0 == "#" }.count
        guard (1...6).contains(hashes) else { return nil }
        let rest = line.dropFirst(hashes)
        guard rest.first == " " else { return nil }
        var title = rest.trimmingCharacters(in: .whitespaces)
        if title.hasSuffix("#") {
            let stripped = String(title.reversed().drop { $0 == "#" }.reversed())
            if stripped.isEmpty || stripped.hasSuffix(" ") { title = stripped.trimmingCharacters(in: .whitespaces) }
        }
        return (hashes, title)
    }

    private static func listItem(_ line: String) -> (Marker, String)? {
        for bullet in ["- ", "* ", "+ "] where line.hasPrefix(bullet) {
            let rest = String(line.dropFirst(2))
            if rest.hasPrefix("[ ] ") { return (.task(false), String(rest.dropFirst(4))) }
            if rest.lowercased().hasPrefix("[x] ") { return (.task(true), String(rest.dropFirst(4))) }
            return (.bullet, rest)
        }
        let digits = line.prefix { $0.isNumber }
        let after = line.dropFirst(digits.count)
        if !digits.isEmpty, digits.count <= 3, after.hasPrefix(". ") || after.hasPrefix(") "), let n = Int(digits) {
            return (.number(n), String(line.dropFirst(digits.count + 2)))
        }
        return nil
    }

    /// `|---|:--:|--:|` gives each column's alignment; anything else is nil.
    static func tableDelimiter(_ line: String) -> [Align]? {
        let trimmed = line.trimmingCharacters(in: .whitespaces)
        guard trimmed.contains("|") else { return nil }
        var aligns: [Align] = []
        for cell in tableCells(trimmed) {
            let left = cell.hasPrefix(":"), right = cell.hasSuffix(":")
            let dashes = cell.dropFirst(left ? 1 : 0).dropLast(right && cell.count > 1 ? 1 : 0)
            guard !dashes.isEmpty, dashes.allSatisfy({ $0 == "-" }) else { return nil }
            aligns.append(left && right ? .center : right ? .trailing : .leading)
        }
        return aligns.isEmpty ? nil : aligns
    }

    /// A row's cells: outer pipes dropped, split on unescaped pipes, `\|` kept as `|`.
    static func tableCells(_ line: String) -> [String] {
        var body = Substring(line.trimmingCharacters(in: .whitespaces))
        if body.hasPrefix("|") { body = body.dropFirst() }
        if body.hasSuffix("|"), !body.hasSuffix("\\|") { body = body.dropLast() }
        var cells: [String] = []
        var cell = ""
        var escaped = false
        for char in body {
            if escaped {
                if char != "|" { cell.append("\\") }
                cell.append(char)
                escaped = false
            } else if char == "\\" {
                escaped = true
            } else if char == "|" {
                cells.append(cell.trimmingCharacters(in: .whitespaces))
                cell = ""
            } else {
                cell.append(char)
            }
        }
        if escaped { cell.append("\\") }
        cells.append(cell.trimmingCharacters(in: .whitespaces))
        return cells
    }
}
