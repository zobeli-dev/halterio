import Foundation
import Testing
@testable import Halterio

private final class Token {}

private func fixture(_ name: String) throws -> String {
    let url = try #require(Bundle(for: Token.self).url(forResource: name, withExtension: "json"))
    return try String(contentsOf: url, encoding: .utf8)
}

/// `watch-*.json` are stream items recorded from a real engine running the
/// mock harness (2026-10-28).
struct WireDecodingTests {
    @Test func decodesRecordedStreams() throws {
        let chats = try Wire.decode([WireChat].self, try fixture("watch-chats"))
        #expect(!chats.isEmpty)
        #expect(chats.allSatisfy { $0.config?.harness == "mock" })
        #expect(chats.contains { $0.archived })
        let sessions = try Wire.decode([WireSession].self, try fixture("watch-sessions"))
        #expect(sessions.allSatisfy { ["idle", "working", "awaitingInput", "errored"].contains($0.status) })
        let spaces = try Wire.decode([WireSpace].self, try fixture("watch-spaces"))
        #expect(spaces.map(\.displayName) == ["web-app"])
    }

    @Test func aPageIsALine() throws {
        let frame = try Wire.decode(WireTranscriptFrame.self, #"""
        {"reset":[{"id":"a","role":"assistant","status":"complete","parts":[
          {"kind":"text","id":"t0","text":"Here it is."},
          {"kind":"html","id":"h:1","path":"/uploads/h_1-page.html","name":"Latency by region"},
          {"kind":"from-the-future","id":"f","path":"/p","name":"Dropped"}
        ]}]}
        """#)
        var transcript = WireTranscript()
        #expect(transcript.apply(frame) == .applied)
        let rows = LiveMapping.transcript(transcript.entries)
        #expect(rows.count == 2)
        guard case let .assistant(_, line) = rows.last else { Issue.record("no page row"); return }
        #expect(line == "Page: Latency by region. Open it on a computer.")
    }

    @Test func mapsARecordedTranscript() throws {
        let frame = try Wire.decode(WireTranscriptFrame.self, try fixture("watch-doc-messages-mock"))
        var transcript = WireTranscript()
        #expect(transcript.apply(frame) == .applied)
        let rows = LiveMapping.transcript(transcript.entries)
        guard case let .user(_, prompt) = rows.first else { Issue.record("no user row"); return }
        #expect(prompt == "Explain how the streaming pipeline works")
        // Text, then a two-step activity rail, then text again.
        let tools = rows.compactMap { row -> [ToolLine]? in if case let .tools(_, lines) = row { lines } else { nil } }
        #expect(tools.count == 1)
        #expect(tools.first?.map(\.verb) == [.ran, .ran])
        #expect(tools.first?.first?.subject == "cargo test --workspace")
        #expect(rows.filter { if case .assistant = $0 { true } else { false } }.count == 2)
    }
}

struct WireTranscriptTests {
    private func entry(_ id: String, _ text: String, role: String = "assistant") throws -> String {
        #"{"id":"\#(id)","role":"\#(role)","parts":[{"kind":"text","id":"t0","text":"\#(text)"}],"status":"streaming"}"#
    }

    @Test func appliesDeltasInOrderAndCatchesDesync() throws {
        var transcript = WireTranscript()
        let reset = try Wire.decode(WireTranscriptFrame.self, #"{"reset":[\#(try entry("u", "hi", role: "user"))]}"#)
        #expect(transcript.apply(reset) == .applied)
        let upsert = try Wire.decode(WireTranscriptFrame.self, #"{"upsert":[{"after":"u","entry":\#(try entry("a", "Hel"))}],"count":2}"#)
        #expect(transcript.apply(upsert) == .applied)
        let append = try Wire.decode(WireTranscriptFrame.self, #"{"append":[{"entry":"a","part":"t0","text":"lo","len":5}],"count":2}"#)
        #expect(transcript.apply(append) == .applied)
        #expect(transcript.entries.map(\.id) == ["u", "a"])
        #expect(transcript.entries[1].parts[0].text == "Hello")
        // A length that doesn't match is the engine's desync tripwire.
        let bad = try Wire.decode(WireTranscriptFrame.self, #"{"append":[{"entry":"a","part":"t0","text":"!","len":9}],"count":2}"#)
        #expect(transcript.apply(bad) == .desync)
    }
}

struct LiveMappingTests {
    @Test func linkPaths() {
        #expect(LiveMapping.linkPath("127.0.0.1:28655") == .loopback)
        #expect(LiveMapping.linkPath("100.96.31.50:28655") == .tailnet)
        #expect(LiveMapping.linkPath("[fd7a:115c:a1e0::6301:1fc7]:28655") == .tailnet)
        #expect(LiveMapping.linkPath("mac.tail1234.ts.net:28655") == .tailnet)
        #expect(LiveMapping.linkPath("192.168.1.20:28655") == .lan)
    }

    @Test func accessRoundTripsThroughSandbox() {
        for access in AccessMode.allCases {
            #expect(LiveMapping.access(sandbox: LiveMapping.sandbox(access).sandbox) == access)
        }
        #expect(LiveMapping.sandbox(.acceptEdits) == ("workspace-write", true))
        // Ask before edits is gone; its wire value reads as Accept edits.
        #expect(LiveMapping.access(sandbox: "workspace-write") == .acceptEdits)
    }

    @Test func readOnlyIsOfferedOnlyWhereTheAgentHoldsIt() {
        #expect(AccessMode.offered(enforcesSandbox: true, current: .acceptEdits) == [.readOnly, .acceptEdits, .fullAccess])
        #expect(AccessMode.offered(enforcesSandbox: false, current: .acceptEdits) == [.acceptEdits, .fullAccess])
        // Already chosen: kept, so the menu never widens access by itself.
        #expect(AccessMode.offered(enforcesSandbox: false, current: .readOnly).contains(.readOnly))
    }

    @Test func harnessesSayWhetherTheyHoldReadOnly() throws {
        let json = #"[{"id":"claude-code","name":"Claude Code","enforcesSandbox":true},{"id":"cursor","name":"Cursor"}]"#
        let harnesses = try Wire.decode([WireHarness].self, json)
        #expect(harnesses.map(\.enforcesSandbox) == [true, false])
    }

    @Test func permissionPromptsMapToTheirOptions() throws {
        let json = #"""
        [{"id":"a","role":"assistant","status":"complete","parts":[{"kind":"input","id":"i","requestId":"req-1","resolved":false,
          "questions":[{"id":"q1","header":"Permission","question":"Run pnpm add -D msw@2?","options":["Allow","Allow for this session","Deny"]}]}]}]
        """#
        let entries = try Wire.decode([WireEntry].self, json)
        let pending = try #require(LiveMapping.pendingRequest(entries, harness: .claudeCode))
        #expect(pending.id == "req-1" && pending.questionID == "q1")
        #expect(pending.kind == .permission(command: "Run pnpm add -D msw@2?"))
        #expect(LiveMapping.label(for: .allow, options: pending.options) == "Allow")
        #expect(LiveMapping.label(for: .allowForThread, options: pending.options) == "Allow for this session")
        #expect(LiveMapping.label(for: .deny, options: pending.options) == "Deny")
    }

    @Test func aContinuationsLinksAreReadAndAnUnreadableOneCostsOnlyTheLink() throws {
        let json = #"""
        {"id":"c","continuedFrom":{"chatId":"old","deviceId":"d","deviceName":"Mac mini","title":"Fix login","at":"2026-12-30T10:00:00.250Z"},
         "continuedTo":{"chatId":"new","deviceId":"d","at":"2026-12-30T10:00:00Z","dismissedAt":"2026-12-30T11:00:00Z"}}
        """#
        let chat = try Wire.decode(WireChat.self, json)
        #expect(chat.continuedFrom == ContinuationLink(chatId: "old", deviceName: "Mac mini", title: "Fix login", atMs: 1_798_624_800_250, dismissed: false))
        #expect(chat.continuedTo == ContinuationLink(chatId: "new", deviceName: "", title: "", atMs: 1_798_624_800_000, dismissed: true))
        let odd = try Wire.decode(WireChat.self, #"{"id":"c","continuedFrom":"?","continuedTo":{"chatId":"new","at":"soon"}}"#)
        #expect(odd.id == "c" && odd.continuedFrom == nil && odd.continuedTo == nil)
    }

    @Test func unreadFinishedTurnsNeedYou() throws {
        let chat = try Wire.decode(WireChat.self, #"{"id":"c","lastSeenAt":"2026-10-28T10:00:00Z"}"#)
        let later = try Wire.decode(WireSession.self, #"{"chatId":"c","status":"idle","lastTurnOutcome":{"status":"completed","finishedAt":"2026-10-28T11:00:00.5Z"}}"#)
        let earlier = try Wire.decode(WireSession.self, #"{"chatId":"c","status":"idle","lastTurnOutcome":{"status":"completed","finishedAt":"2026-10-28T09:00:00Z"}}"#)
        #expect(LiveMapping.indicator(later, chat: chat) == .completed)
        #expect(LiveMapping.indicator(earlier, chat: chat) == .idle)
    }

    @Test func parsesAUnifiedPatch() {
        let patch = """
        diff --git a/src/a.ts b/src/a.ts
        index 1..2 100644
        --- a/src/a.ts
        +++ b/src/a.ts
        @@ -1,2 +1,3 @@
         keep
        -old
        +new
        +added
        """
        let files = LiveMapping.diffFiles(patch: patch, summaries: [])
        #expect(files.map(\.path) == ["src/a.ts"])
        #expect(files[0].lines.map(\.kind) == [.hunk, .context, .removed, .added, .added])
        #expect(files[0].lines.compactMap(\.number) == [1, 2, 2, 3])
    }
}
