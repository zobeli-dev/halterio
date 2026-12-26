import Foundation

/// The words that changed inside an edited line, so a removed line and the
/// added line that replaced it show what differs. The desktop's rules
/// (`crates/ui/src/changes/emphasis.rs`): lines pair index for index inside a
/// run of removals followed by additions, and two lines with too little in
/// common are left alone.
enum DiffEmphasis {
    /// Longer lines are minified code or data: not worth the work.
    static let maxLineLength = 1_000
    /// Line pairs looked at in one file.
    static let maxPairs = 400
    /// The share of the shorter line's words both lines must have in common.
    static let minShared = 0.5
    /// Token pairs compared for one line pair.
    private static let maxCells = 60_000

    /// The changed character ranges of each row of `lines`, by row index.
    /// Offsets count characters of the row's `code`. Rows with nothing to
    /// mark have no entry.
    static func ranges(in lines: [DiffLine]) -> [Int: [Range<Int>]] {
        var out: [Int: [Range<Int>]] = [:]
        var pairs = 0
        var index = 0
        while index < lines.count {
            guard lines[index].kind == .removed else { index += 1; continue }
            let removedStart = index
            while index < lines.count, lines[index].kind == .removed { index += 1 }
            let addedStart = index
            while index < lines.count, lines[index].kind == .added { index += 1 }
            for offset in 0..<min(addedStart - removedStart, index - addedStart) {
                guard pairs < maxPairs else { return out }
                pairs += 1
                guard let marks = pair(lines[removedStart + offset].code, lines[addedStart + offset].code) else { continue }
                if !marks.old.isEmpty { out[removedStart + offset] = marks.old }
                if !marks.new.isEmpty { out[addedStart + offset] = marks.new }
            }
        }
        return out
    }

    /// What changed between an old line and the line that replaced it, as
    /// character ranges of each. Nil when they are equal, too long, or share
    /// too little for marks to say anything.
    static func pair(_ old: String, _ new: String) -> (old: [Range<Int>], new: [Range<Int>])? {
        guard old != new else { return nil }
        let a = Array(old), b = Array(new)
        guard a.count <= maxLineLength, b.count <= maxLineLength else { return nil }
        let left = tokens(a), right = tokens(b)
        guard !left.isEmpty, !right.isEmpty, left.count * right.count <= maxCells else { return nil }

        // Longest common subsequence of the two token lists, filled from the
        // end so the walk below reads forward.
        let width = right.count + 1
        var table = [Int32](repeating: 0, count: (left.count + 1) * width)
        for i in stride(from: left.count - 1, through: 0, by: -1) {
            for j in stride(from: right.count - 1, through: 0, by: -1) {
                table[i * width + j] = same(a, left[i], b, right[j])
                    ? table[(i + 1) * width + j + 1] + 1
                    : max(table[(i + 1) * width + j], table[i * width + j + 1])
            }
        }
        var sharedWords = 0, sharedSolid = 0
        var oldRanges: [Range<Int>] = [], newRanges: [Range<Int>] = []
        var i = 0, j = 0
        while i < left.count, j < right.count {
            if same(a, left[i], b, right[j]) {
                if left[i].kind == .word { sharedWords += 1 }
                if left[i].kind != .space { sharedSolid += 1 }
                i += 1; j += 1
            } else if table[(i + 1) * width + j] >= table[i * width + j + 1] {
                oldRanges.append(left[i].range); i += 1
            } else {
                newRanges.append(right[j].range); j += 1
            }
        }
        while i < left.count { oldRanges.append(left[i].range); i += 1 }
        while j < right.count { newRanges.append(right[j].range); j += 1 }

        // Unrelated lines: marking nearly everything is noise.
        let words = (left.count { $0.kind == .word }, right.count { $0.kind == .word })
        if words.0 == 0, words.1 == 0 {
            let solid = min(left.count { $0.kind != .space }, right.count { $0.kind != .space })
            guard solid > 0, Double(sharedSolid) / Double(solid) >= minShared else { return nil }
        } else {
            let shorter = min(words.0, words.1)
            guard shorter > 0, Double(sharedWords) / Double(shorter) >= minShared else { return nil }
        }
        return (joined(a, oldRanges), joined(b, newRanges))
    }

    // MARK: Tokens

    private enum TokenKind { case word, space, mark }

    private struct Token {
        var kind: TokenKind
        var range: Range<Int>
    }

    /// Words (letters, digits, `_`), runs of whitespace, and every other
    /// character on its own.
    private static func tokens(_ text: [Character]) -> [Token] {
        var out: [Token] = []
        var at = 0
        while at < text.count {
            let kind = kind(of: text[at])
            var end = at + 1
            if kind != .mark {
                while end < text.count, self.kind(of: text[end]) == kind { end += 1 }
            }
            out.append(Token(kind: kind, range: at..<end))
            at = end
        }
        return out
    }

    private static func kind(of character: Character) -> TokenKind {
        if character.isWhitespace { return .space }
        return character.isLetter || character.isNumber || character == "_" ? .word : .mark
    }

    private static func same(_ a: [Character], _ x: Token, _ b: [Character], _ y: Token) -> Bool {
        x.range.count == y.range.count && a[x.range] == b[y.range]
    }

    /// Two changed words with only whitespace between them read as one mark,
    /// and a mark sheds whitespace at its ends unless whitespace is all that
    /// changed (a re-indent).
    private static func joined(_ text: [Character], _ ranges: [Range<Int>]) -> [Range<Int>] {
        var out: [Range<Int>] = []
        for range in ranges {
            if let last = out.last, text[last.upperBound..<range.lowerBound].allSatisfy(\.isWhitespace) {
                out[out.count - 1] = last.lowerBound..<range.upperBound
            } else {
                out.append(range)
            }
        }
        return out.map { range in
            guard !text[range].allSatisfy(\.isWhitespace) else { return range }
            var lower = range.lowerBound, upper = range.upperBound
            while text[lower].isWhitespace { lower += 1 }
            while text[upper - 1].isWhitespace { upper -= 1 }
            return lower..<upper
        }
    }
}

extension DiffLine {
    /// The line without its `+`, `-` or space marker. A hunk header is its own text.
    var code: String {
        kind == .hunk ? text : String(text.dropFirst())
    }

    /// A hunk header as its range and what git names for it (a function, a
    /// heading): `@@ -12,7 +12,9 @@ fn page()` → (`@@ -12,7 +12,9 @@`, `fn page()`).
    var hunkParts: (range: String, context: String) {
        guard text.hasPrefix("@@"), let close = text.dropFirst(2).range(of: "@@") else { return (text, "") }
        let context = text[close.upperBound...].trimmingCharacters(in: .whitespaces)
        return (String(text[..<close.upperBound]), context)
    }
}
