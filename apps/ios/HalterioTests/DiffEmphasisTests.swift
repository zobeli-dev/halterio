import Foundation
import Testing
@testable import Halterio

/// The changed words of an edited line, and the Changes sheet's words.
struct DiffEmphasisTests {
    private func cut(_ text: String, _ ranges: [Range<Int>]) -> [String] {
        let characters = Array(text)
        return ranges.map { String(characters[$0]) }
    }

    @Test func aOneWordChangeMarksThatWordOnBothSides() throws {
        let marks = try #require(DiffEmphasis.pair("const limit = 100;", "const limit = 50;"))
        #expect(cut("const limit = 100;", marks.old) == ["100"])
        #expect(cut("const limit = 50;", marks.new) == ["50"])
    }

    @Test func changedWordsWithOnlyASpaceBetweenReadAsOneMark() throws {
        let old = "/// GET /v1/audit returns the most recent audit events"
        let new = "/// GET /v1/audit returns one page of audit events"
        let marks = try #require(DiffEmphasis.pair(old, new))
        #expect(cut(old, marks.old) == ["the most recent"])
        #expect(cut(new, marks.new) == ["one page of"])
    }

    @Test func anAddedArgumentShedsItsLeadingSpace() throws {
        let marks = try #require(DiffEmphasis.pair("call(a, b)", "call(a, b, c)"))
        #expect(marks.old.isEmpty)
        #expect(cut("call(a, b, c)", marks.new) == [", c"])
    }

    @Test func aReindentMarksTheWhitespace() throws {
        let marks = try #require(DiffEmphasis.pair("  return x;", "      return x;"))
        #expect(marks.new == [0..<6])
    }

    @Test func unrelatedEqualOrLongLinesGetNoMarks() {
        #expect(DiffEmphasis.pair("same", "same") == nil)
        #expect(DiffEmphasis.pair("fn alpha() -> Result<()> {", "#[derive(Debug, Clone)]") == nil)
        #expect(DiffEmphasis.pair("}", "let total = sum(items);") == nil)
        #expect(DiffEmphasis.pair(String(repeating: "x ", count: 600), "y") == nil)
    }

    @Test func punctuationOnlyLinesCompareTheirMarks() throws {
        let marks = try #require(DiffEmphasis.pair("});", "}));"))
        #expect(marks.old.isEmpty)
        #expect(cut("}));", marks.new).joined() == ")")
    }

    @Test func removedLinesPairWithTheAddedLinesAfterThem() {
        let lines = [
            DiffLine(kind: .hunk, number: nil, text: "@@ -1,4 +1,5 @@ fn page()"),
            DiffLine(kind: .context, number: 1, text: " keep"),
            DiffLine(kind: .removed, number: 2, text: "-let limit = 100;"),
            DiffLine(kind: .removed, number: 3, text: "-let offset = 0;"),
            DiffLine(kind: .added, number: 2, text: "+let limit = 50;"),
            DiffLine(kind: .added, number: 3, text: "+let offset = 10;"),
            DiffLine(kind: .added, number: 4, text: "+let extra = true;"),
        ]
        let marks = DiffEmphasis.ranges(in: lines)
        #expect(Set(marks.keys) == [2, 3, 4, 5])
        #expect(cut(lines[2].code, marks[2] ?? []) == ["100"])
        #expect(cut(lines[5].code, marks[5] ?? []) == ["10"])
        // An added line with no removed partner, and a lone addition, stay plain.
        #expect(DiffEmphasis.ranges(in: [DiffLine(kind: .added, number: 1, text: "+new")]).isEmpty)
    }

    @Test func aLineLosesItsMarkerAndAHunkHeaderSplits() {
        #expect(DiffLine(kind: .added, number: 1, text: "+  let a = 1").code == "  let a = 1")
        #expect(DiffLine(kind: .context, number: 1, text: " ").code == "")
        let named = DiffLine(kind: .hunk, number: nil, text: "@@ -18,9 +18,14 @@ export async function request").hunkParts
        #expect(named.range == "@@ -18,9 +18,14 @@")
        #expect(named.context == "export async function request")
        let bare = DiffLine(kind: .hunk, number: nil, text: "@@ -0,0 +1,58 @@").hunkParts
        #expect(bare.range == "@@ -0,0 +1,58 @@")
        #expect(bare.context == "")
    }

    @Test func thePatchSaysWhichFilesAreNewDeletedOrRenamed() {
        let patch = """
        diff --git a/new.ts b/new.ts
        new file mode 100644
        index 0000000..1
        --- /dev/null
        +++ b/new.ts
        @@ -0,0 +1 @@
        +hello
        diff --git a/gone.ts b/gone.ts
        deleted file mode 100644
        index 1..0000000
        --- a/gone.ts
        +++ /dev/null
        @@ -1 +0,0 @@
        -bye
        diff --git a/old.ts b/moved.ts
        similarity index 100%
        rename from old.ts
        rename to moved.ts
        diff --git a/edit.ts b/edit.ts
        index 1..2 100644
        --- a/edit.ts
        +++ b/edit.ts
        @@ -1 +1 @@
        -a
        +b
        """
        let files = LiveMapping.diffFiles(patch: patch, summaries: [])
        #expect(files.map(\.status) == [.added, .deleted, .renamed, .modified])
        #expect(files.map(\.status.word) == ["New", "Deleted", "Renamed", nil])
        #expect(files[0].lines.map(\.kind) == [.hunk, .added])
    }
}
