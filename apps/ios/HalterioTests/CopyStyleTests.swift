import Foundation
import Testing

/// UI copy uses curly apostrophes (“Couldn’t”, “isn’t”). Scans the app's
/// Swift sources for a straight one between letters inside a string
/// literal. Allowed: the demo's agent replies and the prompts sent to agents
/// (what an agent writes), generated bindings, comments and log lines.
struct CopyStyleTests {
    static let allowedFiles: Set<String> = ["DemoBackend.swift", "PullRequestHandoff.swift"]

    @Test func uiStringsUseCurlyApostrophes() throws {
        let tests = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
        let sources = tests.deletingLastPathComponent().appending(path: "Halterio")
        let enumerator = try #require(FileManager.default.enumerator(at: sources, includingPropertiesForKeys: nil))
        let literal = try Regex(#""((?:[^"\\\n]|\\.)*)""#)
        let straight = try Regex(#"[A-Za-z]'[A-Za-z]"#)
        var found: [String] = []
        var scanned = 0
        for case let url as URL in enumerator where url.pathExtension == "swift" {
            guard !url.path.contains("/Generated/"), !Self.allowedFiles.contains(url.lastPathComponent) else { continue }
            scanned += 1
            let text = try String(contentsOf: url, encoding: .utf8)
            for (index, line) in text.split(separator: "\n", omittingEmptySubsequences: false).enumerated() {
                let trimmed = line.trimmingCharacters(in: .whitespaces)
                if trimmed.hasPrefix("//") || trimmed.hasPrefix("*") || line.contains("log.") || line.contains("Log.") { continue }
                for match in line.matches(of: literal) where match.output[1].substring.map({ $0.contains(straight) }) == true {
                    found.append("\(url.lastPathComponent):\(index + 1): \(match.output[0].substring ?? "")")
                }
            }
        }
        #expect(scanned > 50, "the sources weren’t found at \(sources.path)")
        #expect(found.isEmpty, "straight apostrophes in UI strings:\n\(found.joined(separator: "\n"))")
    }
}
