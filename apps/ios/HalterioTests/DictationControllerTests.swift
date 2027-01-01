@preconcurrency import AVFoundation
import Foundation
import Testing
@testable import Halterio

/// What each gesture and button does with a recording, and where its words
/// end up. Android has the same tests.
@MainActor
struct DictationControllerTests {
    /// A controller over `LiveDictationTests.Fake`, whose words the test says.
    @MainActor private final class Phone {
        let fake: LiveDictationTests.Fake
        var problem: String?
        var notices: [String: String] = [:]
        var stored: [String: String] = [:]
        private(set) var controller: DictationController!

        init(limit: Duration? = nil, permits: Bool = true, finishes: Bool = true) {
            fake = LiveDictationTests.Fake(finishes: finishes, permits: permits)
            let recorder = LiveDictation(engine: fake.engine)
            controller = DictationController(
                recorder: { recorder },
                limit: { limit },
                problem: { [unowned self] in self.problem },
                notice: { [unowned self] key, text in self.notices[key] = text },
                editDraft: { [unowned self] key, edit in self.stored[key] = edit(self.stored[key] ?? "") }
            )
        }

        func composer(_ key: String = "fix-auth", draft: String = "") -> Composer {
            let composer = Composer(key, draft: draft)
            controller.attach(composer.dictation)
            return composer
        }

        func until(_ condition: () -> Bool) async {
            for _ in 0 ..< 1000 where !condition() { try? await Task.sleep(for: .milliseconds(2)) }
        }

        /// Pressed, and the `count`th recording is under way.
        func hold(_ key: String = "fix-auth", recording count: Int = 1) async {
            controller.pressBegan(key)
            await until { controller.live?.phase == .recording && fake.started.value.count == count }
        }

        func tap(_ key: String = "fix-auth") async {
            await hold(key)
            controller.pressLocked()
        }

        func say(_ words: String, recording: Int = 1) async {
            // A composer preloads a model while the press starts. Loads can
            // run out of order. Speak into the model the recording took.
            guard let model = fake.started.value.dropFirst(recording - 1).first else {
                Issue.record("Recording \(recording) did not start")
                return
            }
            fake.say(words, model: model)
            // Nothing shows them: give them time to reach the press.
            try? await Task.sleep(for: .milliseconds(30))
        }

        func ended() async { await until { controller.live == nil } }
    }

    @MainActor private final class Composer {
        var draft: String
        var sent: [String] = []
        var deliveries: [DictationDelivery] = []
        var sends = true
        private(set) var dictation: DictationComposer!

        init(_ key: String, draft: String) {
            self.draft = draft
            dictation = DictationComposer(
                key: key,
                draft: { [unowned self] in self.draft },
                setDraft: { [unowned self] in self.draft = $0 },
                send: { [unowned self] text, delivery in
                    guard self.sends, !Dictation.isBlank(text) else { return false }
                    self.sent.append(text)
                    self.deliveries.append(delivery)
                    return true
                }
            )
        }
    }

    @Test func lettingGoSendsTheDraftAndTheWords() async {
        let phone = Phone()
        let composer = phone.composer(draft: "Looks good")
        await phone.hold()
        #expect(phone.fake.micIsOn)
        await phone.say("merge it.")
        #expect(composer.draft == "Looks good", "Nothing is drafted while it records")
        phone.controller.pressReleased()
        await phone.ended()
        #expect(!phone.fake.micIsOn)
        #expect(composer.sent == ["Looks good merge it."])
        #expect(composer.deliveries == [.standard])
        #expect(composer.draft.isEmpty)
    }

    @Test func aTapRecordsHandsFreeAndStopFillsTheDraft() async {
        let phone = Phone()
        let composer = phone.composer(draft: "Looks good ")
        await phone.tap()
        #expect(phone.controller.live?.hold.isLocked == true)
        phone.controller.pressReleased()
        #expect(phone.controller.live?.phase == .recording, "A late lift does nothing once hands-free")
        await phone.say("merge it.")
        phone.controller.stop()
        await phone.ended()
        #expect(composer.draft == "Looks good merge it.")
        #expect(composer.sent.isEmpty)
    }

    @Test func slidingUpAndLettingGoLocks() async {
        let phone = Phone()
        _ = phone.composer()
        await phone.hold()
        phone.controller.pressArmed(.lock)
        phone.controller.pressReleased()
        #expect(phone.controller.live?.hold == .init(isLocked: true, armed: .lock), "The bar knows it was slid open")
        #expect(phone.fake.micIsOn)
        phone.controller.discard()
    }

    @Test func slidingLeftAndLettingGoKeepsTheDraftAsItWas() async {
        let phone = Phone()
        let composer = phone.composer(draft: "Looks good")
        await phone.hold()
        await phone.say("never mind")
        phone.controller.pressArmed(.cancel)
        phone.controller.pressReleased()
        #expect(phone.controller.live == nil)
        await phone.until { !phone.fake.micIsOn }
        #expect(!phone.fake.micIsOn)
        #expect(composer.draft == "Looks good")
        #expect(composer.sent.isEmpty)
    }

    @Test func theSystemTakingTheTouchNeverSends() async {
        let phone = Phone()
        let composer = phone.composer()
        await phone.hold()
        phone.controller.pressInterrupted()
        #expect(phone.controller.live?.hold.isLocked == true)
        #expect(phone.fake.micIsOn)
        #expect(composer.sent.isEmpty)
        phone.controller.discard()
    }

    @Test func lettingGoWhileThePermissionIsAskedForGoesOnHandsFree() async {
        let phone = Phone(permits: false)
        _ = phone.composer()
        phone.controller.pressBegan("fix-auth")
        #expect(phone.controller.live?.phase == .preparing)
        phone.controller.pressReleased()
        #expect(phone.controller.live?.hold.isLocked == true)
        await phone.fake.permissionGate.open()
        await phone.until { phone.controller.live?.phase == .recording }
        #expect(phone.controller.live?.phase == .recording)
        #expect(phone.fake.micIsOn)
        phone.controller.discard()
    }

    @Test func sendFromTheBarSteersWhenAsked() async {
        let phone = Phone()
        let composer = phone.composer()
        await phone.tap()
        await phone.say("use the old API")
        phone.controller.send(.steer)
        await phone.ended()
        #expect(composer.sent == ["use the old API"])
        #expect(composer.deliveries == [.steer])
    }

    @Test func sendAfterStopStillSends() async {
        let phone = Phone(finishes: false)
        let composer = phone.composer()
        await phone.tap()
        await phone.say("merge it.")
        phone.controller.stop()
        #expect(phone.controller.live?.phase == .finishing(send: nil))
        phone.controller.send(.standard)
        await phone.fake.finishGate.open()
        await phone.ended()
        #expect(composer.sent == ["merge it."])
    }

    @Test func pressingAgainWhileTheLastOneFinishesRecordsTheNext() async {
        let phone = Phone(finishes: false)
        let composer = phone.composer(draft: "First:")
        await phone.hold()
        await phone.say("run the tests")
        phone.controller.pressReleased()
        await phone.hold(recording: 2)
        await phone.say("then push", recording: 2)
        #expect(composer.sent.isEmpty)
        await phone.fake.finishGate.open()
        await phone.until { !composer.sent.isEmpty }
        #expect(composer.sent == ["First: run the tests"])
        #expect(phone.controller.live != nil, "The second one records on")
        phone.controller.pressReleased()
        await phone.ended()
        #expect(composer.sent == ["First: run the tests", "then push"])
    }

    @Test func nothingIsSentFromTheBackground() async {
        let phone = Phone(finishes: false)
        let composer = phone.composer()
        await phone.hold()
        await phone.say("merge it.")
        phone.controller.pressReleased()
        phone.controller.enteredBackground()
        await phone.fake.finishGate.open()
        await phone.ended()
        #expect(composer.sent.isEmpty)
        #expect(composer.draft == "merge it.")
    }

    @Test func aRecordingGoesOnInTheBackground() async {
        let phone = Phone()
        _ = phone.composer()
        await phone.tap()
        phone.controller.enteredBackground()
        #expect(phone.controller.live?.phase == .recording)
        #expect(phone.fake.micIsOn)
        phone.controller.discard()
    }

    @Test func aMessageThatCannotBeSentWaitsInTheDraft() async {
        let phone = Phone()
        let composer = phone.composer(draft: "Looks good")
        composer.sends = false
        await phone.hold()
        await phone.say("merge it.")
        phone.controller.pressReleased()
        await phone.ended()
        #expect(composer.draft == "Looks good merge it.")
    }

    @Test func aCallEndsItIntoTheDraft() async {
        let phone = Phone()
        let composer = phone.composer()
        await phone.hold()
        await phone.say("merge it.")
        phone.fake.events.value.first?(.interrupted)
        await phone.ended()
        #expect(phone.controller.live == nil)
        #expect(composer.draft == "merge it.")
        #expect(composer.sent.isEmpty)
    }

    @Test func leavingTheSessionKeepsTheWordsInItsDraft() async {
        let phone = Phone()
        phone.stored["fix-auth"] = "Looks good"
        let composer = phone.composer(draft: "Looks good")
        await phone.tap()
        await phone.say("merge it.")
        phone.controller.detach(composer.dictation)
        await phone.ended()
        #expect(!phone.fake.micIsOn)
        #expect(phone.stored["fix-auth"] == "Looks good merge it.")
        #expect(composer.sent.isEmpty)
    }

    @Test func closingNewSessionDropsTheRecording() async {
        let phone = Phone()
        let composer = phone.composer(Dictation.newSession)
        await phone.tap(Dictation.newSession)
        phone.controller.detach(composer.dictation)
        #expect(phone.controller.live == nil)
        await phone.until { !phone.fake.micIsOn }
        #expect(!phone.fake.micIsOn)
        #expect(phone.stored.isEmpty)
    }

    @Test func textTypedMeanwhileStaysAheadOfTheWords() async {
        let phone = Phone()
        let composer = phone.composer(draft: "Looks")
        await phone.tap()
        composer.draft = "Looks great,"
        await phone.say("merge it.")
        phone.controller.stop()
        await phone.ended()
        #expect(composer.draft == "Looks great, merge it.")
    }

    @Test func aComputersRecordingStopsAtItsLimit() async {
        let phone = Phone(limit: .milliseconds(150))
        let composer = phone.composer()
        await phone.tap()
        await phone.say("merge it.")
        await phone.ended()
        #expect(phone.notices["fix-auth"] == Dictation.minuteLimit)
        #expect(composer.draft == "merge it.")
        #expect(composer.sent.isEmpty)
    }

    @Test func aProblemIsSaidBeforeTheMicStarts() async {
        let phone = Phone()
        _ = phone.composer()
        phone.problem = Dictation.noComputer
        phone.controller.pressBegan("fix-auth")
        #expect(phone.controller.live == nil)
        #expect(phone.fake.captures.value == 0)
        #expect(phone.notices["fix-auth"] == Dictation.noComputer)
        phone.problem = nil
        await phone.tap()
        #expect(phone.notices["fix-auth"] == nil, "The next recording clears it")
        phone.controller.discard()
    }
}

/// A computer transcribes the whole recording once it stops.
struct TranscribedAtTheEndTests {
    private func buffer(_ count: Int, _ value: Int16) -> AVAudioPCMBuffer {
        PCM16.buffer([Int16](repeating: value, count: count).withUnsafeBytes { Data($0) })!
    }

    @Test func theComputerGetsEverythingHeard() async throws {
        let heard = LockIsolated(Data())
        let model = DictationEngine.transcribedAtTheEnd { pcm in
            heard.setValue(pcm)
            return " merge it. "
        }
        let input = DictationInput()
        input.append(buffer(100, 1))
        let results = try await model.start(input, PCM16.format)
        input.append(buffer(100, 2))
        input.end()
        await model.finish()
        #expect(heard.value.count == 400)
        #expect(heard.value[0] == 1)
        #expect(heard.value[200] == 2)
        var said: [DictationResult] = []
        for try await result in results { said.append(result) }
        #expect(said == [DictationResult(text: " merge it. ", isFinal: true)])
    }

    @Test func itsFailureEndsTheWords() async throws {
        let model = DictationEngine.transcribedAtTheEnd { _ in throw VoiceError("That computer is busy.") }
        let results = try await model.start(DictationInput(), PCM16.format)
        await model.finish()
        do {
            for try await _ in results {}
            Issue.record("Expected the computer's failure")
        } catch {
            #expect(DictationError.userMessage(for: error, didStart: true) == "That computer is busy.")
        }
    }

    @Test func neverMoreThanAMinute() async throws {
        let size = LockIsolated(0)
        let model = DictationEngine.transcribedAtTheEnd { pcm in
            size.setValue(pcm.count)
            return ""
        }
        let input = DictationInput()
        _ = try await model.start(input, PCM16.format)
        for _ in 0 ..< 61 { input.append(buffer(16_000, 1)) }
        await model.finish()
        #expect(size.value == 16_000 * 2 * 60)
    }
}
