@preconcurrency import AVFoundation
import Foundation
import Testing
@testable import Halterio

/// Phone voice mode: where dictated words go (the same rules as Android's),
/// the Settings → Voice choice, and the recording format a computer takes.
struct DictationRuleTests {
    private let token = DictationToken(composer: "fix-auth", draft: "Looks good")

    @Test func wordsJoinTheDraftWithOneSpace() {
        #expect(Dictation.outcome(transcript: "merge it.", token: token, composer: "fix-auth", draft: "Looks good")
            == .inserted("Looks good merge it."))
    }

    @Test func anEmptyDraftTakesTheWordsAsTheyAre() {
        let empty = DictationToken(composer: Dictation.newSession, draft: "")
        #expect(Dictation.outcome(transcript: "Add a test.", token: empty, composer: Dictation.newSession, draft: "")
            == .inserted("Add a test."))
    }

    @Test func aDraftEndingInWhitespaceGetsNoExtraSpace() {
        for draft in ["Looks good ", "Looks good\n", "Looks good\t"] {
            let token = DictationToken(composer: "s", draft: draft)
            #expect(Dictation.outcome(transcript: "merge it.", token: token, composer: "s", draft: draft)
                == .inserted(draft + "merge it."))
        }
    }

    @Test func theTranscriptIsTrimmed() {
        #expect(Dictation.outcome(transcript: "  \n merge it. \n", token: token, composer: "fix-auth", draft: "Looks good")
            == .inserted("Looks good merge it."))
    }

    @Test func nothingHeardLeavesTheDraft() {
        for transcript in ["", "   ", "\n\t "] {
            let outcome = Dictation.outcome(transcript: transcript, token: token, composer: "fix-auth", draft: "Looks good")
            #expect(outcome == .empty)
            #expect(outcome.notice == "No speech heard. Your draft is unchanged.")
        }
    }

    @Test func anotherSessionsComposerIsStale() {
        let outcome = Dictation.outcome(transcript: "merge it.", token: token, composer: "other", draft: "Looks good")
        #expect(outcome == .stale)
        #expect(outcome.notice == "Your draft changed, so the dictation wasn’t added.")
        #expect(Dictation.outcome(transcript: "merge it.", token: token, composer: nil, draft: "Looks good") == .stale)
        #expect(Dictation.outcome(transcript: "merge it.", token: token, composer: Dictation.newSession, draft: "Looks good")
            == .stale)
    }

    @Test func aChangedDraftIsStaleEvenWithNoWords() {
        #expect(Dictation.outcome(transcript: "merge it.", token: token, composer: "fix-auth", draft: "Looks good!") == .stale)
        #expect(Dictation.outcome(transcript: "merge it.", token: token, composer: "fix-auth", draft: "") == .stale)
        // Staleness is checked first: the person's edit is what they see.
        #expect(Dictation.outcome(transcript: " ", token: token, composer: "fix-auth", draft: "Looks") == .stale)
    }

    @Test func elapsedTimeReadsLikeAClock() {
        #expect(Dictation.elapsed(0) == "0:00")
        #expect(Dictation.elapsed(7.9) == "0:07")
        #expect(Dictation.elapsed(60) == "1:00")
        #expect(Dictation.elapsed(-1) == "0:00")
    }

    @Test func computerRowsSayWhereTheyStand() {
        #expect(ComputerVoiceStatus.of(online: false, checking: true, readiness: .isReady) == .offline)
        #expect(ComputerVoiceStatus.of(online: true, checking: true, readiness: .isReady) == .checking)
        #expect(ComputerVoiceStatus.of(online: true, checking: false, readiness: nil) == .checking)
        #expect(ComputerVoiceStatus.of(online: true, checking: false, readiness: .isReady) == .ready)
        let older = VoiceReadiness(ready: false, needsUpdate: true, message: "Update Halterio on that computer to transcribe there.")
        #expect(ComputerVoiceStatus.of(online: true, checking: false, readiness: older).label == "Needs an update")
        let missing = VoiceReadiness(ready: false, message: "Download the speech model.")
        #expect(ComputerVoiceStatus.of(online: true, checking: false, readiness: missing).label == "Download the speech model.")
        #expect(ComputerVoiceStatus.of(online: false, checking: false, readiness: nil).label == "Offline")
        #expect(ComputerVoiceStatus.checking.label == "Checking…")
    }
}

struct VoiceSettingsTests {
    private func defaults() -> UserDefaults {
        let suite = "dev.halterio.tests.voice.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        return defaults
    }

    @Test func thisPhoneIsTheDefault() {
        #expect(VoiceSettings.load(from: defaults()) == VoiceSettings(mode: .thisPhone, computerID: nil))
    }

    @Test func theChoiceIsKept() {
        let defaults = defaults()
        VoiceSettings(mode: .computer, computerID: "studio").save(to: defaults)
        #expect(VoiceSettings.load(from: defaults) == VoiceSettings(mode: .computer, computerID: "studio"))
        // Back to this phone: the computer stays chosen for next time.
        VoiceSettings(mode: .thisPhone, computerID: "studio").save(to: defaults)
        #expect(VoiceSettings.load(from: defaults) == VoiceSettings(mode: .thisPhone, computerID: "studio"))
        VoiceSettings(mode: .thisPhone, computerID: nil).save(to: defaults)
        #expect(VoiceSettings.load(from: defaults).computerID == nil)
    }

    @Test func anUnknownModeFallsBackToThisPhone() {
        let defaults = defaults()
        defaults.set("cloud", forKey: VoiceSettings.modeKey)
        #expect(VoiceSettings.load(from: defaults).mode == .thisPhone)
    }

    @Test @MainActor func theModelSavesWhatSettingsPicks() {
        let defaults = defaults()
        let voice = VoiceModel(workspace: DemoBackend.makeWorkspace(speed: 0), engine: DemoVoiceEngine(speed: 0), defaults: defaults)
        voice.settings.mode = .computer
        voice.settings.computerID = "air"
        #expect(VoiceSettings.load(from: defaults) == VoiceSettings(mode: .computer, computerID: "air"))
        let again = VoiceModel(workspace: DemoBackend.makeWorkspace(speed: 0), engine: DemoVoiceEngine(speed: 0), defaults: defaults)
        #expect(again.settings == VoiceSettings(mode: .computer, computerID: "air"))
    }
}

/// The model end to end on the demo engine (no microphone).
@MainActor
struct VoiceModelTests {
    private func model(_ settings: VoiceSettings = VoiceSettings()) -> VoiceModel {
        let suite = "dev.halterio.tests.voice.\(UUID().uuidString)"
        let defaults = UserDefaults(suiteName: suite)!
        defaults.removePersistentDomain(forName: suite)
        settings.save(to: defaults)
        return VoiceModel(workspace: DemoBackend.makeWorkspace(speed: 0), engine: DemoVoiceEngine(speed: 0), defaults: defaults)
    }

    private func delivered(_ voice: VoiceModel) async -> VoiceModel.Delivery? {
        for _ in 0 ..< 100 {
            if let delivery = voice.delivery { return delivery }
            try? await Task.sleep(for: .milliseconds(50))
        }
        return nil
    }

    @Test func theWordsGoIntoTheDraftOnScreenAndAreNeverSent() async throws {
        let voice = model()
        voice.composerAppeared("fix-auth")
        await voice.start(composer: "fix-auth", draft: "Looks good")
        #expect(voice.phase.isRecording("fix-auth"))
        voice.stop()
        #expect(voice.phase == .transcribing(composer: "fix-auth"))
        let delivery = try #require(await delivered(voice))
        // Only the composer on screen takes it.
        #expect(voice.accept(delivery, composer: "other", draft: "Looks good") == nil)
        #expect(voice.accept(delivery, composer: "fix-auth", draft: "Looks good")
            == "Looks good \(DemoVoiceEngine.transcript)")
        #expect(voice.notice == nil)
        #expect(voice.phase == .idle)
    }

    @Test func anEditDuringTheRecordingKeepsTheDraft() async throws {
        let voice = model()
        voice.composerAppeared("fix-auth")
        await voice.start(composer: "fix-auth", draft: "Looks good")
        voice.stop()
        let delivery = try #require(await delivered(voice))
        #expect(voice.accept(delivery, composer: "fix-auth", draft: "Looks great") == nil)
        #expect(voice.notice == VoiceModel.Notice(composer: "fix-auth", text: Dictation.staleMessage))
        // The next recording clears it.
        await voice.start(composer: "fix-auth", draft: "Looks great")
        #expect(voice.notice == nil)
    }

    @Test func anotherComposerOnTopMakesItStale() async throws {
        let voice = model()
        voice.composerAppeared("fix-auth")
        await voice.start(composer: "fix-auth", draft: "")
        voice.stop()
        voice.composerAppeared(Dictation.newSession)
        let delivery = try #require(await delivered(voice))
        #expect(voice.accept(delivery, composer: "fix-auth", draft: "") == nil)
        #expect(voice.accept(delivery, composer: Dictation.newSession, draft: "") == nil)
        #expect(voice.notice?.composer == Dictation.newSession)
        #expect(voice.notice?.text == Dictation.staleMessage)
    }

    @Test func leavingTheComposerDropsTheRecording() async {
        let voice = model()
        voice.composerAppeared("fix-auth")
        await voice.start(composer: "fix-auth", draft: "")
        voice.composerDisappeared("fix-auth")
        #expect(voice.phase == .idle)
        #expect(voice.delivery == nil)
    }

    @Test func aComputerMustBeChosenAndOnline() async {
        let none = model(VoiceSettings(mode: .computer, computerID: nil))
        none.composerAppeared("fix-auth")
        await none.start(composer: "fix-auth", draft: "draft")
        #expect(none.phase == .idle)
        #expect(none.notice?.text == "Choose a computer in Settings → Voice.")

        let offline = model(VoiceSettings(mode: .computer, computerID: "build-box"))
        offline.composerAppeared("fix-auth")
        await offline.start(composer: "fix-auth", draft: "draft")
        #expect(offline.phase == .idle)
        #expect(offline.notice?.text == "build-box is offline. Choose another computer in Settings → Voice.")

        let gone = model(VoiceSettings(mode: .computer, computerID: "forgotten"))
        gone.composerAppeared("fix-auth")
        await gone.start(composer: "fix-auth", draft: "draft")
        #expect(gone.notice?.text == Dictation.noComputer)

        let ready = model(VoiceSettings(mode: .computer, computerID: "studio"))
        ready.composerAppeared("fix-auth")
        await ready.start(composer: "fix-auth", draft: "draft")
        #expect(ready.phase.isRecording("fix-auth"))
    }

    @Test func settingsAsksOnlineComputers() async {
        let voice = model(VoiceSettings(mode: .computer, computerID: "studio"))
        await voice.checkReadiness()
        let hosts = Dictionary(uniqueKeysWithValues: voice.computers.map { ($0.id, $0) })
        #expect(voice.status(hosts["studio"]!) == .ready)
        #expect(voice.status(hosts["build-box"]!) == .offline)
        #expect(voice.readiness["build-box"] == nil)
        if case .unavailable = voice.status(hosts["air"]!) {} else { Issue.record("air should say why") }
    }
}

/// What the recorder hands a computer: mono 16-bit at 16 kHz.
struct RecordingFormatTests {
    @Test func audioIsConvertedTo16kMonoPCM16() throws {
        let source = try #require(AVAudioFormat(standardFormatWithSampleRate: 44_100, channels: 2))
        let buffer = try #require(AVAudioPCMBuffer(pcmFormat: source, frameCapacity: 44_100))
        buffer.frameLength = 44_100
        for channel in 0 ..< 2 {
            let samples = buffer.floatChannelData![channel]
            for index in 0 ..< 44_100 { samples[index] = 0.5 * sin(Float(index) * 2 * .pi * 440 / 44_100) }
        }
        let converter = try #require(AVAudioConverter(from: source, to: PCM16.format))
        let pcm = PCM16.convert(buffer, with: converter, last: true)
        // One second: 16 000 samples of 2 bytes, give or take the filter's edge.
        #expect(abs(pcm.count - 32_000) <= 64)
        #expect(pcm.count % 2 == 0)
        let peak = pcm.withUnsafeBytes { $0.bindMemory(to: Int16.self).map { abs(Int($0)) }.max() ?? 0 }
        #expect(peak > 10_000 && peak < 20_000)
        // And back to floats for the phone's recognizer.
        let floats = try #require(PCM16.floatBuffer(pcm))
        #expect(Int(floats.frameLength) == pcm.count / 2)
        #expect(floats.format.sampleRate == 16_000)
    }

    @Test func aMinuteIsTheMost() {
        #expect(PCM16.maxBytes == 16_000 * 2 * 60)
        #expect(Dictation.pcmBytes(seconds: 1.5) == 48_000)
    }
}
