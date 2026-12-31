@preconcurrency import AVFoundation
import Foundation
import Testing
@testable import Halterio

/// Phone voice mode: how dictated words join a draft (the same as Android's),
/// the Settings → Voice choice, and the recording format a computer takes.
struct DictationRuleTests {
    @Test func wordsJoinTheDraftWithOneSpace() {
        #expect(Dictation.joined("Looks good", "merge it.") == "Looks good merge it.")
    }

    @Test func anEmptyDraftTakesTheWordsAsTheyAre() {
        #expect(Dictation.joined("", "Add a test.") == "Add a test.")
    }

    @Test func aDraftEndingInWhitespaceGetsNoExtraSpace() {
        for draft in ["Looks good ", "Looks good\n", "Looks good\t"] {
            #expect(Dictation.joined(draft, "merge it.") == draft + "merge it.")
        }
    }

    @Test func theWordsAreTrimmed() {
        #expect(Dictation.joined("Looks good", "  \n merge it. \n") == "Looks good merge it.")
    }

    @Test func nothingHeardLeavesTheDraft() {
        for words in ["", "   ", "\n\t "] {
            #expect(Dictation.joined("Looks good ", words) == "Looks good ")
            #expect(Dictation.isBlank(words))
        }
        #expect(!Dictation.isBlank(" a "))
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

    /// A composer on screen, kept by the test.
    @MainActor private final class Screen {
        var draft: String
        var sent: [String] = []
        private(set) var composer: DictationComposer!

        init(_ key: String, draft: String = "") {
            self.draft = draft
            composer = DictationComposer(
                key: key, draft: { [unowned self] in self.draft }, setDraft: { [unowned self] in self.draft = $0 },
                send: { [unowned self] text, _ in self.sent.append(text); return true }
            )
        }
    }

    private func until(_ condition: () -> Bool) async {
        for _ in 0 ..< 500 where !condition() { try? await Task.sleep(for: .milliseconds(5)) }
    }

    @Test func stopPutsTheWordsInTheDraft() async {
        let voice = model()
        let screen = Screen("fix-auth", draft: "Looks good")
        voice.attach(screen.composer)
        voice.dictation.pressBegan("fix-auth")
        voice.dictation.pressLocked()
        await until { voice.dictation.live?.phase == .recording }
        voice.dictation.stop()
        await until { voice.dictation.live == nil }
        #expect(screen.draft == "Looks good \(DemoVoiceEngine.transcript)")
        #expect(screen.sent.isEmpty)
        #expect(voice.notices.isEmpty)
    }

    @Test func aSessionLeftMeanwhileKeepsTheWords() async {
        let voice = model(VoiceSettings(mode: .computer, computerID: "studio"))
        var drafts = ["fix-auth": "Looks good"]
        voice.editDraft = { key, edit in drafts[key] = edit(drafts[key] ?? "") }
        let screen = Screen("fix-auth", draft: "Looks good")
        voice.attach(screen.composer)
        voice.dictation.pressBegan("fix-auth")
        voice.dictation.pressLocked()
        await until { voice.dictation.live?.phase == .recording }
        voice.dictation.detach(screen.composer)
        await until { voice.dictation.live == nil }
        #expect(drafts["fix-auth"] == "Looks good \(DemoVoiceEngine.transcript)")
    }

    @Test func aComputerMustBeChosenAndOnline() {
        for (id, problem) in [
            (nil, "Choose a computer in Settings → Voice."),
            ("build-box", "build-box is offline. Choose another computer in Settings → Voice."),
            ("forgotten", Dictation.noComputer),
        ] as [(String?, String)] {
            let voice = model(VoiceSettings(mode: .computer, computerID: id))
            let screen = Screen("fix-auth", draft: "draft")
            voice.attach(screen.composer)
            voice.dictation.pressBegan("fix-auth")
            #expect(voice.dictation.live == nil)
            #expect(voice.notices["fix-auth"] == problem)
            voice.dismissNotice("fix-auth")
            #expect(voice.notices.isEmpty)
            #expect(screen.draft == "draft")
        }
    }

    @Test func theDemoScriptsRunOnce() async {
        let voice = model()
        voice.demoScript = .dictated(draft: "Looks good, merge it.")
        let new = Screen(Dictation.newSession)
        voice.attach(new.composer)
        #expect(new.draft.isEmpty)
        let session = Screen("fix-auth")
        voice.attach(session.composer)
        #expect(session.draft == "Looks good, merge it. \(DemoVoiceEngine.transcript)")
        voice.demoScript = .recording
        let other = Screen("ios-app")
        voice.attach(other.composer)
        #expect(voice.dictation.live?.hold.isLocked == true)
        voice.dictation.discard()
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
        // And back to a buffer, as the WAV feed plays it.
        let again = try #require(PCM16.buffer(pcm))
        #expect(Int(again.frameLength) == pcm.count / 2)
        #expect(again.int16ChannelData?[0][100] == pcm.withUnsafeBytes { $0.bindMemory(to: Int16.self)[100] })
    }

    @Test func aMinuteIsTheMost() {
        #expect(PCM16.maxBytes == 16_000 * 2 * 60)
        #expect(Dictation.pcmBytes(seconds: 1.5) == 48_000)
    }
}
