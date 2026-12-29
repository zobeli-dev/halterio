// Adapted from OpenCode's mobile app (MIT, Copyright (c) 2026 Anomaly): THIRD_PARTY_NOTICES.md.
@preconcurrency import AVFoundation
import Foundation
import Testing
import UIKit
@testable import Halterio

/// Dictation's audio session against a fake: how it's set up, which mic it
/// picks, how long it's held after each kind of press, and what lets it go.
struct DictationAudioTests {
    final class FakeSession: DictationAudioSessionControlling, @unchecked Sendable {
        private let lock = NSRecursiveLock()
        private var _calls: [String] = []
        var calls: [String] { lock.withLock { _calls } }

        var category: AVAudioSession.Category = .soloAmbient
        var mode: AVAudioSession.Mode = .default
        var categoryOptions: AVAudioSession.CategoryOptions = []
        var isOtherAudioPlaying = false
        var sampleRate: Double = 44_100
        var ioBufferDuration: TimeInterval = 0.010
        var preferredSampleRate: Double = 0
        var preferredIOBufferDuration: TimeInterval = 0
        var allowHapticsAndSystemSoundsDuringRecording = false
        var prefersNoInterruptionsFromSystemAlerts = false
        var preferredInputPortType: AVAudioSession.Port?
        var availableInputPortTypes: [AVAudioSession.Port] = [.builtInMic]
        var outputPortTypes: [AVAudioSession.Port] = [.bluetoothA2DP]
        var inputPortTypes: [AVAudioSession.Port] = [.builtInMic]
        var isActive = false
        /// iOS refusing to deactivate (`isBusy`) while something still plays.
        var refusesDeactivation = false

        private func record(_ call: String) { lock.withLock { _calls.append(call) } }
        func clearCalls() { lock.withLock { _calls = [] } }

        func setCategory(_ category: AVAudioSession.Category, mode: AVAudioSession.Mode, options: AVAudioSession.CategoryOptions) throws {
            record("category")
            self.category = category
            self.mode = mode
            categoryOptions = options
        }

        func setPreferredSampleRate(_ sampleRate: Double) throws {
            record("rate=\(Int(sampleRate))")
            preferredSampleRate = sampleRate
        }

        func setPreferredIOBufferDuration(_ duration: TimeInterval) throws {
            record("buffer=\(Int((duration * 1000).rounded()))")
            preferredIOBufferDuration = duration
        }

        func setAllowHapticsAndSystemSoundsDuringRecording(_ value: Bool) throws {
            record("haptics=\(value)")
            allowHapticsAndSystemSoundsDuringRecording = value
        }

        func setPrefersNoInterruptionsFromSystemAlerts(_ value: Bool) throws {
            record("noInterruptions=\(value)")
            prefersNoInterruptionsFromSystemAlerts = value
        }

        func setPreferredInput(_ portType: AVAudioSession.Port) throws {
            record("input=\(portType.rawValue)")
            preferredInputPortType = portType
        }

        func setActive(_ active: Bool, options: AVAudioSession.SetActiveOptions) throws {
            record(active ? "active" : "inactive notify=\(options.contains(.notifyOthersOnDeactivation))")
            if !active, refusesDeactivation { throw NSError(domain: NSOSStatusErrorDomain, code: 560_030_580) }
            isActive = active
        }
    }

    /// A hold's timer, fired by the test.
    final class Timers: @unchecked Sendable {
        private let lock = NSLock()
        private var waiting: [(Duration, CheckedContinuation<Void, Never>)] = []
        private var watchers: [(Int, CheckedContinuation<Void, Never>)] = []

        var requested: [Duration] { lock.withLock { waiting.map(\.0) } }

        func sleep(_ duration: Duration) async {
            await withCheckedContinuation { continuation in
                let ready = lock.withLock {
                    waiting.append((duration, continuation))
                    let count = waiting.count
                    let (ready, rest) = (watchers.filter { $0.0 <= count }, watchers.filter { $0.0 > count })
                    watchers = rest
                    return ready
                }
                ready.forEach { $0.1.resume() }
            }
        }

        /// Returns once `count` holds are waiting: a hold's timer starts on its own task.
        func requests(_ count: Int = 1) async -> [Duration] {
            await withCheckedContinuation { continuation in
                let now = lock.withLock {
                    if waiting.count >= count { return true }
                    watchers.append((count, continuation))
                    return false
                }
                if now { continuation.resume() }
            }
            return requested
        }

        func fireAll() {
            let fired = lock.withLock { defer { waiting = [] }; return waiting }
            fired.forEach { $0.1.resume() }
        }
    }

    final class Harness: @unchecked Sendable {
        let session = FakeSession()
        let generation = LockIsolated(1)
        let now = LockIsolated<TimeInterval>(100)
        let timers = Timers()
        let center = NotificationCenter()
        let lines = LockIsolated<[String]>([])
        let audio: DictationAudio

        init() {
            audio = DictationAudio(DictationAudio.Environment(
                session: session,
                generation: { [generation] in generation.value },
                uptime: { [now] in now.value },
                sleep: { [timers] in await timers.sleep($0) },
                notifications: center,
                queue: nil,
                log: { [lines] line in lines.withValue { $0.append(line) } }
            ))
        }

        /// One press: the mic on for `seconds`, then released as `end`.
        @discardableResult
        func press(_ end: DictationEnd, recording seconds: TimeInterval = 3) throws -> DictationAudio.Hold? {
            let id = try audio.activate()
            now.withValue { $0 += seconds }
            audio.recordingStopped(id)
            audio.release(end, owner: generation.value)
            return audio.hold
        }

        /// A press whose mic has stopped and that's still finalizing.
        func finishing(recording seconds: TimeInterval = 3) throws {
            let id = try audio.activate()
            now.withValue { $0 += seconds }
            audio.recordingStopped(id)
        }

        /// Media playing at 48 kHz with a 23 ms buffer.
        func playMedia() {
            session.isOtherAudioPlaying = true
            session.sampleRate = 48_000
            session.ioBufferDuration = 0.023
        }

        func wait(_ seconds: TimeInterval) { now.withValue { $0 += seconds } }
    }

    // MARK: Setup

    @Test func activatesA2DPPlayAndRecordWithTheSpeakerAndNeverHFP() throws {
        let harness = Harness()
        let session = harness.session
        _ = try harness.audio.activate()
        #expect(session.category == .playAndRecord)
        #expect(session.mode == .default)
        #expect(session.categoryOptions == [.mixWithOthers, .allowBluetoothA2DP, .defaultToSpeaker])
        #expect(!session.categoryOptions.contains(.allowBluetoothHFP))
        #expect(session.isActive)
        #expect(session.allowHapticsAndSystemSoundsDuringRecording)
        #expect(session.prefersNoInterruptionsFromSystemAlerts)
        // The input is chosen once the session is active (QA1799).
        let calls = session.calls
        #expect(calls.firstIndex(of: "active")! < calls.firstIndex(of: "input=MicrophoneBuiltIn")!)
        #expect(harness.lines.value.first == "dictation_route out=BluetoothA2DPOutput in=MicrophoneBuiltIn other=0 preferred=0Hz/0ms format=44100Hz/10ms")
    }

    @Test func aWiredOrUSBMicWinsOverTheBuiltInOne() throws {
        let harness = Harness()
        harness.session.availableInputPortTypes = [.builtInMic, .headsetMic]
        _ = try harness.audio.activate()
        #expect(harness.session.preferredInputPortType == .headsetMic)

        let usb = Harness()
        usb.session.availableInputPortTypes = [.builtInMic, .usbAudio]
        _ = try usb.audio.activate()
        #expect(usb.session.preferredInputPortType == .usbAudio)

        // Already in place: nothing is set.
        let builtIn = Harness()
        builtIn.session.preferredInputPortType = .builtInMic
        _ = try builtIn.audio.activate()
        #expect(!builtIn.session.calls.contains { $0.hasPrefix("input=") })
    }

    @Test func matchesWhatsPlayingAndKeepsItUntilTheSessionIsDeactivated() throws {
        let harness = Harness()
        let session = harness.session
        session.isOtherAudioPlaying = true
        session.sampleRate = 48_000
        session.ioBufferDuration = 0.023
        let id = try harness.audio.activate()
        #expect(session.preferredSampleRate == 48_000)
        #expect(session.preferredIOBufferDuration == 0.023)

        // The mic stopping lets alerts back in, and changes nothing else.
        harness.wait(3)
        harness.audio.recordingStopped(id)
        #expect(!session.prefersNoInterruptionsFromSystemAlerts)
        #expect(session.preferredSampleRate == 48_000)
        #expect(session.isActive)

        // Held (an insert with media playing): still matched, still active.
        harness.audio.release(.insert, owner: 1)
        #expect(harness.audio.hold?.seconds == 8)
        #expect(session.preferredSampleRate == 48_000)
        #expect(session.preferredIOBufferDuration == 0.023)
        #expect(session.isActive)

        // Released: deactivated first, then the preferences cleared.
        session.clearCalls()
        harness.audio.endHold(.background)
        #expect(session.calls == ["inactive notify=true", "rate=0", "buffer=0", "haptics=false"])
        #expect(!session.isActive)
    }

    @Test func withNothingPlayingNoStaleRateIsPinned() throws {
        let harness = Harness()
        harness.session.sampleRate = 16_000
        harness.session.ioBufferDuration = 0.016
        harness.session.preferredSampleRate = 24_000
        harness.session.preferredIOBufferDuration = 0.02
        _ = try harness.audio.activate()
        #expect(harness.session.preferredSampleRate == 0)
        #expect(harness.session.preferredIOBufferDuration == 0)
    }

    // MARK: How long it's held

    @Test(arguments: [
        (DictationEnd.cancel, 3.0, false, false, 10.0),
        (.cancel, 3, true, false, 10),
        (.insert, 1, false, false, 10),
        (.send, 1, true, false, 10),
        (.insert, 3, false, false, 15),
        (.insert, 3, true, false, 8),
        (.send, 3, true, false, 0),
        (.send, 3, true, true, 6),
        (.send, 3, false, false, 12),
        (.send, 3, false, true, 12),
        (.failed, 3, false, false, 0),
        (.failed, 1, true, false, 0),
    ])
    func thePolicy(end: DictationEnd, recorded: TimeInterval, otherAudio: Bool, backToBack: Bool, seconds: TimeInterval) {
        #expect(DictationHoldPolicy.seconds(for: end, recorded: recorded, otherAudio: otherAudio, backToBack: backToBack) == seconds)
    }

    @Test func eachEndHoldsForItsTime() async throws {
        let cancel = Harness()
        #expect(try cancel.press(.cancel)?.seconds == 10)
        #expect(await cancel.timers.requests() == [.seconds(10)])

        let short = Harness()
        #expect(try short.press(.insert, recording: 1.2)?.seconds == 10)

        let insert = Harness()
        #expect(try insert.press(.insert)?.seconds == 15)

        let sendSilent = Harness()
        #expect(try sendSilent.press(.send)?.seconds == 12)
        #expect(sendSilent.lines.value.last == "dictation_session_held end=send hold=12s other=0 recorded=3s")
    }

    @Test func aSendWhileMediaPlaysLetsGoAtOnceUnlessItsASecondPress() throws {
        let harness = Harness()
        harness.session.isOtherAudioPlaying = true
        #expect(try harness.press(.send) == nil)
        #expect(!harness.session.isActive)
        #expect(harness.lines.value.last == "dictation_session_released reason=immediate end=send held=0s other=1")

        // Again within 15 s: held briefly for a third.
        harness.wait(10)
        #expect(try harness.press(.send)?.seconds == 6)
        #expect(harness.session.isActive)

        // Long after: let go at once again.
        harness.audio.cancelHold()
        harness.wait(20)
        #expect(try harness.press(.send) == nil)
    }

    @Test func aHoldExpiresAndDeactivates() async throws {
        let harness = Harness()
        try harness.press(.send)
        #expect(await harness.timers.requests() == [.seconds(12)])
        harness.wait(12)
        harness.timers.fireAll()
        #expect(await eventually { harness.audio.hold == nil })
        #expect(!harness.session.isActive)
        #expect(harness.lines.value.last == "dictation_session_released reason=expired end=send held=12s other=0")
    }

    @Test func aNewPressTakesTheHeldSessionAsItIs() throws {
        let harness = Harness()
        try harness.press(.insert)
        harness.session.clearCalls()
        _ = try harness.audio.activate()
        #expect(harness.audio.hold == nil)
        #expect(!harness.session.calls.contains { $0.hasPrefix("inactive") })
        #expect(!harness.session.calls.contains("category"), "the held session is reconfigured")
    }

    // MARK: What lets it go early

    @Test func sendingOrLeavingEndsOnlyAnInsertsHold() throws {
        let send = Harness()
        try send.press(.send)
        send.audio.endHold(.sent)
        send.audio.endHold(.left)
        #expect(send.audio.hold != nil)
        #expect(send.session.isActive)

        let insert = Harness()
        try insert.press(.insert)
        insert.audio.endHold(.sent)
        #expect(insert.audio.hold == nil)
        #expect(!insert.session.isActive)

        let left = Harness()
        try left.press(.insert)
        left.audio.endHold(.left)
        #expect(left.audio.hold == nil)
        #expect(!left.session.isActive)
    }

    @Test func anInterruptionEndsAnyHold() throws {
        for end in [DictationEnd.cancel, .insert, .send] {
            let harness = Harness()
            try harness.press(end)
            harness.audio.endHold(.interrupted)
            #expect(harness.audio.hold == nil)
            #expect(!harness.session.isActive)
            #expect(harness.session.preferredSampleRate == 0)
        }
    }

    @Test func anotherAppStartingToPlayEndsTheHold() throws {
        let harness = Harness()
        try harness.press(.insert)
        func hint(_ type: AVAudioSession.SilenceSecondaryAudioHintType) {
            harness.center.post(
                name: AVAudioSession.silenceSecondaryAudioHintNotification, object: nil,
                userInfo: [AVAudioSessionSilenceSecondaryAudioHintTypeKey: type.rawValue]
            )
        }
        hint(.end)
        #expect(harness.audio.hold != nil)
        harness.wait(4)
        hint(.begin)
        #expect(harness.audio.hold == nil)
        #expect(!harness.session.isActive)
        #expect(harness.lines.value.last == "dictation_session_released reason=silenced end=insert held=4s other=0")
    }

    @Test func leavingTheAppEndsTheHold() throws {
        let harness = Harness()
        try harness.press(.cancel)
        harness.center.post(name: UIApplication.didEnterBackgroundNotification, object: nil)
        #expect(harness.audio.hold == nil)
        #expect(!harness.session.isActive)
    }

    /// Another owner claiming the session (bumping the generation) ends the
    /// hold and keeps the session, but for the rate and buffer dictation asked
    /// for.
    @Test func anotherOwnerIsLeftAlone() throws {
        let harness = Harness()
        harness.playMedia()
        try harness.press(.insert)
        harness.session.clearCalls()
        harness.generation.withValue { $0 += 1 }
        harness.center.post(name: AVAudioSession.routeChangeNotification, object: nil)
        #expect(harness.audio.hold == nil)
        #expect(harness.session.calls == ["rate=0", "buffer=0"])
        #expect(harness.session.isActive)
        #expect(harness.lines.value.last?.hasPrefix("dictation_session_released reason=claimed") == true)

        // Nor does an explicit release once it's another's.
        let late = Harness()
        try late.press(.send)
        late.generation.withValue { $0 += 1 }
        late.session.clearCalls()
        late.audio.endHold(.background)
        #expect(late.session.calls.isEmpty)
    }

    @Test func aStoppedMicUnderAnotherOwnerLeavesItsSettings() throws {
        let harness = Harness()
        let id = try harness.audio.activate()
        harness.generation.withValue { $0 += 1 }
        harness.audio.recordingStopped(id)
        #expect(harness.session.prefersNoInterruptionsFromSystemAlerts)
    }

    @Test func anOlderRecordingsStopNeverTouchesTheNewerOne() throws {
        let harness = Harness()
        let first = try harness.audio.activate()
        _ = try harness.audio.activate()
        harness.audio.recordingStopped(first)
        #expect(harness.session.prefersNoInterruptionsFromSystemAlerts)
    }

    @Test func capturingThatNeverStartedDeactivatesAtOnce() throws {
        let harness = Harness()
        harness.audio.release(.insert, owner: 1)
        #expect(harness.audio.hold == nil)
        #expect(harness.session.calls.first == "inactive notify=true")
    }

    /// A refused deactivation leaves the session in play-and-record: turning
    /// haptics off then muted the app's haptics until a reboot.
    @Test func aRefusedDeactivationLeavesHapticsAndPreferencesOn() throws {
        let harness = Harness()
        harness.playMedia()
        try harness.press(.insert)
        harness.session.refusesDeactivation = true
        harness.session.clearCalls()
        harness.audio.endHold(.background)
        #expect(harness.session.calls == ["inactive notify=true"])
        #expect(harness.session.isActive)
        #expect(harness.session.allowHapticsAndSystemSoundsDuringRecording)
        #expect(harness.session.preferredSampleRate == 48_000)
    }

    /// The media server restarting drops every session's setup: the hold
    /// goes, so the next press sets it all up again.
    @Test func aMediaServicesResetDropsTheHold() throws {
        let harness = Harness()
        try harness.press(.insert)
        harness.center.post(name: AVAudioSession.mediaServicesWereResetNotification, object: nil)
        #expect(harness.audio.hold == nil)
        #expect(harness.lines.value.last == "dictation_session_reset held=1 recording=0")

        harness.session.clearCalls()
        _ = try harness.audio.activate()
        #expect(harness.session.calls.contains("active"))
    }

    @Test func aMediaServicesResetWhileRecordingRulesOutAHold() throws {
        let harness = Harness()
        let id = try harness.audio.activate()
        harness.center.post(name: AVAudioSession.mediaServicesWereResetNotification, object: nil)
        harness.wait(3)
        harness.audio.recordingStopped(id)
        harness.audio.release(.insert, owner: 1)
        #expect(harness.audio.hold == nil)
        #expect(harness.lines.value.last == "dictation_session_released reason=interrupted end=insert held=0s other=0")
    }

    // MARK: What rules out a hold while it records or finalizes

    @Test func anInterruptionWhileRecordingRulesOutAHold() throws {
        let harness = Harness()
        let id = try harness.audio.activate()
        harness.center.post(
            name: AVAudioSession.interruptionNotification, object: nil,
            userInfo: [AVAudioSessionInterruptionTypeKey: AVAudioSession.InterruptionType.began.rawValue]
        )
        harness.wait(3)
        harness.audio.recordingStopped(id)
        harness.audio.release(.insert, owner: 1)
        #expect(harness.audio.hold == nil)
        #expect(!harness.session.isActive)
        #expect(harness.lines.value.last == "dictation_session_released reason=interrupted end=insert held=0s other=0")

        // The next recording isn't affected.
        #expect(try harness.press(.insert)?.seconds == 15)
    }

    /// The mic stalling (an interruption, an engine configuration change)
    /// finalizes what was heard, and the session is released as failed,
    /// whatever the controller said.
    @Test func anInterruptedRecordingIsReleasedAsFailed() async throws {
        let fake = LiveDictationTests.Fake()
        let dictation = LiveDictation(engine: fake.engine)
        let press = dictation.begin()
        let stream = try await dictation.start(press)
        let ended = Task { do { for try await _ in stream {} } catch {} }
        for _ in 0..<500 where fake.started.value.isEmpty { try await Task.sleep(for: .milliseconds(2)) }
        dictation.ends(press, .send)
        fake.events.value.first?(.interrupted)
        await ended.value
        for _ in 0..<500 where fake.releasedEnds.value.isEmpty { try await Task.sleep(for: .milliseconds(2)) }
        #expect(fake.releasedEnds.value == [.failed])
    }

    @Test func leavingTheAppWhileFinishingRulesOutAHold() throws {
        let harness = Harness()
        try harness.finishing()
        harness.center.post(name: UIApplication.didEnterBackgroundNotification, object: nil)
        harness.audio.release(.send, owner: 1)
        #expect(harness.audio.hold == nil)
        #expect(!harness.session.isActive)
        #expect(harness.lines.value.last == "dictation_session_released reason=background end=send held=0s other=0")

        // Back in front: a recording ends held again.
        harness.center.post(name: UIApplication.willEnterForegroundNotification, object: nil)
        #expect(try harness.press(.send)?.seconds == 12)
    }

    @Test func sendingWhileAnInsertFinishesRulesOutItsHold() throws {
        let harness = Harness()
        try harness.finishing()
        harness.audio.endHold(.sent)
        harness.audio.release(.insert, owner: 1)
        #expect(harness.audio.hold == nil)
        #expect(!harness.session.isActive)
        #expect(harness.lines.value.last == "dictation_session_released reason=sent end=insert held=0s other=0")

        // Leaving the session does the same.
        let left = Harness()
        try left.finishing()
        left.audio.endHold(.left)
        left.audio.release(.insert, owner: 1)
        #expect(left.audio.hold == nil)

        // A dictated send keeps its own hold.
        let send = Harness()
        try send.finishing()
        send.audio.endHold(.sent)
        send.audio.release(.send, owner: 1)
        #expect(send.audio.hold?.seconds == 12)
    }

    /// Claimed by another while a recording finalizes: no hold after it, and
    /// only the rate and buffer dictation asked for are cleared, never the
    /// session itself.
    @Test func anotherOwnerWhileFinishingRulesOutAHoldAndClearsDictationsPreferences() throws {
        let harness = Harness()
        harness.playMedia()
        try harness.finishing()
        harness.generation.withValue { $0 += 1 }
        harness.session.clearCalls()
        harness.audio.release(.insert, owner: 1)
        #expect(harness.audio.hold == nil)
        #expect(harness.session.calls == ["rate=0", "buffer=0"])
        #expect(harness.session.isActive)
        #expect(harness.lines.value.last == "dictation_session_released reason=claimed end=insert held=0s other=1")

        // A rate and buffer the other set since are its own.
        let theirs = Harness()
        theirs.playMedia()
        try theirs.finishing()
        theirs.generation.withValue { $0 += 1 }
        theirs.session.preferredSampleRate = 24_000
        theirs.session.preferredIOBufferDuration = 0.02
        theirs.session.clearCalls()
        theirs.audio.release(.insert, owner: 1)
        #expect(theirs.session.calls.isEmpty)
    }

    /// A newer press's session is never touched by an older press's release.
    @Test func anOlderPressesReleaseLeavesTheNewerRecording() throws {
        let harness = Harness()
        try harness.finishing()
        harness.generation.withValue { $0 += 1 }
        _ = try harness.audio.activate()
        harness.session.clearCalls()
        harness.audio.release(.insert, owner: 1)
        #expect(harness.session.calls.isEmpty)
        // Still the newer one's to end.
        harness.audio.release(.failed, owner: 2)
        #expect(!harness.session.calls.isEmpty)
    }

    /// A recording cancelled while it finalizes is released as a cancel, once.
    @Test func aCancelDiscardsARecordingStillFinalizing() async throws {
        let fake = LiveDictationTests.Fake(finishes: false)
        let dictation = LiveDictation(engine: fake.engine)
        let press = dictation.begin()
        let stream = try await dictation.start(press)
        let ended = Task { do { for try await _ in stream {} } catch {} }
        for _ in 0..<500 where fake.started.value.isEmpty { try await Task.sleep(for: .milliseconds(2)) }
        dictation.ends(press, .insert)
        let stopping = Task { await dictation.stop(press) }
        for _ in 0..<500 where fake.micsStopped.value == 0 { try await Task.sleep(for: .milliseconds(2)) }
        await dictation.cancel(press)
        #expect(fake.releasedEnds.value == [.cancel])
        await ended.value
        await fake.finishGate.open()
        await stopping.value
        #expect(fake.releasedEnds.value == [.cancel])
    }

    /// A retry (`reconfiguring: true`) reapplies the audio category even when the
    /// cached properties match, and clears any pinned sample rate or I/O buffer.
    @Test func reconfiguringActivateReappliesCategoryAndClearsPreferredFormat() throws {
        let harness = Harness()
        harness.playMedia()
        let first = try harness.audio.activate()
        #expect(harness.session.preferredSampleRate == 48_000)
        harness.audio.deactivateSync(recording: first)
        harness.session.clearCalls()
        // Cached category/mode/options still read as `.playAndRecord`, and media is playing.
        _ = try harness.audio.activate(reconfiguring: true)
        #expect(harness.session.calls.contains("category"))
        #expect(harness.session.calls.contains("active"))
        #expect(harness.session.preferredSampleRate == 0)
        #expect(harness.session.preferredIOBufferDuration == 0)
    }

    /// A failed older recording's `deactivate(recording:)` never tears down a
    /// newer recording's active session.
    @Test func deactivateScopedToOlderRecordingLeavesNewerRecordingActive() throws {
        let harness = Harness()
        let first = try harness.audio.activate()
        let second = try harness.audio.activate()
        harness.session.clearCalls()
        harness.audio.deactivateSync(recording: first)
        #expect(harness.session.calls.isEmpty)
        #expect(harness.session.isActive)
        harness.audio.deactivateSync(recording: second)
        #expect(!harness.session.isActive)
    }

    /// `withActive(recording:)` runs for the live recording, throws
    /// `CancellationError` once superseded, and throws retryable
    /// `audioFormatUnavailable` if media services reset mid-start.
    @Test func withActiveTracksOwnershipAndMediaServicesReset() throws {
        let harness = Harness()
        let first = try harness.audio.activate()
        var ran = false
        try harness.audio.withActive(recording: first) { ran = true }
        #expect(ran)

        harness.center.post(name: AVAudioSession.mediaServicesWereResetNotification, object: nil)
        #expect(throws: DictationError.audioFormatUnavailable) {
            try harness.audio.withActive(recording: first) {}
        }

        let second = try harness.audio.activate()
        #expect(throws: CancellationError.self) {
            try harness.audio.withActive(recording: first) {}
        }
        var ranSecond = false
        try harness.audio.withActive(recording: second) { ranSecond = true }
        #expect(ranSecond)
    }

    private func eventually(_ condition: () -> Bool) async -> Bool {
        for _ in 0..<500 where !condition() { try? await Task.sleep(for: .milliseconds(2)) }
        return condition()
    }
}
