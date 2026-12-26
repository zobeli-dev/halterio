import Foundation
import Testing
@testable import Halterio

/// `LiveBackend.rebuild` without a computer: a connection that never dials,
/// fed frames as its watch stream would deliver them.
@MainActor
struct LiveRebuildTests {
    private func rig() -> (Workspace, LiveBackend, HostConnection) {
        let store = PairedHostStore(directory: nil)
        let (workspace, live) = LiveBackend.makeWorkspace(store: store)
        let paired = PairedHost(
            id: "mac", name: "Mac", hostKey: Data(), fingerprint: "", addresses: [], scopes: ["drive"], pairedAt: .now
        )
        store.upsert(paired)
        let connection = HostConnection(id: "mac", paired: paired, device: nil, backend: live)
        live.connections["mac"] = connection
        return (workspace, live, connection)
    }

    private func frame(_ json: String) throws -> WireTranscriptFrame {
        try Wire.decode(WireTranscriptFrame.self, json)
    }

    private func placeholder(_ id: String) -> ThreadSummary {
        ThreadSummary(
            id: id, hostID: "mac", project: .none, title: "New session", branch: nil, additions: 0, deletions: 0,
            model: ModelChoice(harness: .claudeCode, model: "Opus 5.5", reasoning: "high"), access: .acceptEdits,
            indicator: .working, activity: nil, updatedAt: .now
        )
    }

    @Test func anUnchangedRebuildWritesNothing() throws {
        let (workspace, live, connection) = rig()
        connection.placeholders["p"] = placeholder("p")
        var threadWrites = 0
        workspace.onThreadsChange = { _ in threadWrites += 1 }
        connection.receiveTranscript([try frame(#"{"reset":[{"id":"u","role":"user","parts":[{"kind":"text","id":"t","text":"hi"}]}]}"#)], chatID: "c")
        live.rebuild()
        #expect(threadWrites == 1)
        let rows = try #require(workspace.transcripts["c"])
        #expect(rows == [.user(id: "u", text: "hi")])
        // Nothing changed: the same rows, no list write (and no notifier pass).
        live.rebuild()
        live.rebuild()
        #expect(threadWrites == 1)
        #expect(connection.mappedTranscript("c") == rows)
    }

    @Test func onlyTheChangedChatIsMappedAgain() throws {
        let (workspace, live, connection) = rig()
        connection.receiveTranscript([try frame(#"{"reset":[{"id":"u","role":"user","parts":[{"kind":"text","id":"t","text":"one"}]}]}"#)], chatID: "a")
        connection.receiveTranscript([try frame(#"{"reset":[{"id":"u","role":"user","parts":[{"kind":"text","id":"t","text":"two"}]}]}"#)], chatID: "b")
        live.rebuild()
        let before = try #require(workspace.transcripts["a"])
        connection.receiveTranscript([try frame(#"{"upsert":[{"after":"u","entry":{"id":"r","role":"assistant","parts":[{"kind":"text","id":"t","text":"reply"}]}}],"count":2}"#)], chatID: "b")
        live.rebuild()
        #expect(workspace.transcripts["a"] == before)
        #expect(workspace.transcripts["b"]?.count == 2)
    }

    @Test func rebuildKeepsPlaceholdersAndDrainsSentFollowUps() throws {
        let (workspace, live, connection) = rig()
        connection.placeholders["p"] = placeholder("p")
        workspace.queued["c"] = ["first", "second"]
        connection.receiveTranscript([try frame(#"{"reset":[{"id":"u","role":"user","parts":[{"kind":"text","id":"t","text":"first"}]}]}"#)], chatID: "c")
        live.rebuild()
        #expect(workspace.threads.map(\.id) == ["p"])
        #expect(workspace.queued["c"] == ["second"])
        // The host's row replaces the placeholder once it echoes it; until
        // then a rebuild keeps it, once.
        live.rebuild()
        #expect(workspace.threads.map(\.id) == ["p"])
    }

    @Test func drainingMatchesFollowUpsWithFilesByTheirFiles() {
        // The computer writes its own trailer: the same files, other words.
        let sent = Attachments.withAttachments("Look at this, from the computer", paths: ["/uploads/a.png"])
        let queued = LiveBackend.drainQueued(
            ["c": [Attachments.withAttachments("Look at this", paths: ["/uploads/a.png"]), "next"]],
            transcripts: ["c": [.user(id: "u", text: sent)]]
        )
        #expect(queued["c"] == ["next"])
    }

    /// The row's activity line reads the last wire entry; it says what
    /// mapping the whole transcript would.
    @Test func activityLineMatchesTheMappedTranscript() throws {
        let cases = [
            #"[{"id":"a","role":"assistant","parts":[{"kind":"text","id":"t","text":"Let me look."},{"kind":"tool","id":"x","call":{"kind":"exec","command":"cargo test"}}]}]"#,
            #"[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"exec","command":"ls"}},{"kind":"text","id":"t","text":"Done."}]}]"#,
            #"[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"readFile","path":"a.rs"}},{"kind":"text","id":"t","text":""},{"kind":"reasoning","id":"r","text":"hm"}]}]"#,
            #"[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"readFile","path":"a.rs"}},{"kind":"tool","id":"y","call":{"kind":"todo"}}]}]"#,
            #"[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"exec","command":"ls"}}]},{"id":"b","role":"assistant","parts":[{"kind":"reasoning","id":"r","text":"…"}]}]"#,
            #"[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"exec","command":"ls"}}]},{"id":"u","role":"user","parts":[{"kind":"text","id":"t","text":"stop"}]}]"#,
            #"[{"id":"a","role":"assistant","parts":[{"kind":"tool","id":"x","call":{"kind":"exec","command":"ls"}},{"kind":"error","id":"e","message":"boom"}]}]"#,
            #"[]"#,
        ]
        for json in cases {
            let entries = try Wire.decode([WireEntry].self, json)
            var expected: ToolLine?
            if case let .tools(_, lines) = LiveMapping.transcript(entries).last { expected = lines.last }
            #expect(LiveMapping.activity(entries) == expected, "\(json)")
        }
    }
}

/// `WatchDocMessages` with `openingTail`: the last parts first
/// (`historyPending`), then the whole history, then deltas.
struct OpeningTailTests {
    private func frame(_ json: String) throws -> WireTranscriptFrame {
        try Wire.decode(WireTranscriptFrame.self, json)
    }

    private let tail = #"{"historyPending":true,"reset":[{"id":"a2","role":"assistant","parts":[{"kind":"text","id":"t","text":"latest"}]}]}"#
    private let full = #"{"reset":[{"id":"u1","role":"user","parts":[{"kind":"text","id":"t","text":"first"}]},{"id":"a2","role":"assistant","parts":[{"kind":"text","id":"t","text":"latest"}]}],"count":2}"#

    @Test func theTailShowsThenTheFullHistoryReplacesIt() throws {
        var transcript = WireTranscript()
        #expect(transcript.apply(try frame(tail)) == .applied)
        #expect(transcript.entries.map(\.id) == ["a2"])
        #expect(!transcript.complete)
        #expect(transcript.apply(try frame(full)) == .applied)
        #expect(transcript.entries.map(\.id) == ["u1", "a2"])
        #expect(transcript.complete)
        // Deltas after the full reset apply to the whole history.
        let append = #"{"append":[{"entry":"a2","part":"t","text":"!","len":7}],"count":2}"#
        #expect(transcript.apply(try frame(append)) == .applied)
        #expect(transcript.entries.last?.parts.first?.text == "latest!")
    }

    @Test func aTailNeverReplacesAFullHistory() throws {
        var transcript = WireTranscript()
        _ = transcript.apply(try frame(full))
        // A resubscribe (after a desync) opens with a tail again.
        #expect(transcript.apply(try frame(tail)) == .applied)
        #expect(transcript.entries.map(\.id) == ["u1", "a2"])
        #expect(transcript.complete)
    }

    @Test func anEngineWithoutTheTailSendsOnlyTheFullReset() throws {
        var transcript = WireTranscript()
        #expect(transcript.apply(try frame(full)) == .applied)
        #expect(transcript.complete && transcript.entries.count == 2)
    }

    @MainActor
    @Test func aBatchLandsInOrderAndADesyncDropsTheRest() throws {
        let connection = HostConnection(id: "mac", paired: nil, device: nil, backend: LiveBackend(store: PairedHostStore(directory: nil)))
        connection.receiveTranscript([try frame(tail), try frame(full)], chatID: "c")
        #expect(connection.transcripts["c"]?.entries.map(\.id) == ["u1", "a2"])
        let bad = #"{"append":[{"entry":"a2","part":"t","text":"!","len":99}],"count":2}"#
        let late = #"{"upsert":[{"after":"a2","entry":{"id":"a3","role":"assistant","parts":[]}}],"count":3}"#
        connection.receiveTranscript([try frame(bad), try frame(late)], chatID: "c")
        // Unchanged: the fresh subscription's reset heals it.
        #expect(connection.transcripts["c"]?.entries.map(\.id) == ["u1", "a2"])
        #expect(connection.mappedTranscript("c")?.count == 2)
    }

    @Test func framesDecodeOffTheMainThreadAndArriveInOrder() async throws {
        let (stream, continuation) = AsyncStream<[String]>.makeStream()
        let bridge = DecodedStreamBridge<WireTranscriptFrame> { frames in
            continuation.yield(frames.map { $0.reset?.first?.id ?? $0.upsert.first?.entry.id ?? "?" })
        }
        for index in 0 ..< 50 {
            bridge.onItem(json: #"{"upsert":[{"after":null,"entry":{"id":"e\#(index)","role":"user","parts":[]}}]}"#)
        }
        bridge.onItem(json: "not json")
        var seen: [String] = []
        for await batch in stream {
            seen += batch
            if seen.count == 50 { break }
        }
        #expect(seen == (0 ..< 50).map { "e\($0)" })
    }
}
