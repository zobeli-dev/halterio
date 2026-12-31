package dev.halterio.android.dictation

import dev.halterio.android.voice.DictationText
import dev.halterio.android.voice.live.*
import dev.halterio.android.voice.live.DictationController.Phase
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.channels.Channel
import kotlinx.coroutines.test.StandardTestDispatcher
import kotlinx.coroutines.test.TestScope
import kotlinx.coroutines.test.runTest
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/** What each gesture and button does with a recording, and where its words end up. */
@OptIn(ExperimentalCoroutinesApi::class)
class DictationControllerTests {
    private inner class Phone(val test: TestScope, limit: Int? = null, granted: Boolean = true) {
        val results = mutableListOf<Channel<DictationResult>>()
        val finishing = mutableListOf<CompletableDeferred<Unit>>()
        var micsOn = 0
        var problem: String? = null
        val permission = CompletableDeferred<Boolean>()
        val notices = mutableMapOf<String, String>()
        val stored = mutableMapOf<String, String>()
        val haptics = mutableListOf<DictationHaptic>()
        lateinit var interrupt: () -> Unit

        private val recorder = LiveDictation(
            DictationEngine(
                isPermissionGranted = { granted },
                requestPermission = { permission.await() },
                startCapture = { _, onEvent ->
                    micsOn++
                    interrupt = { onEvent(DictationCaptureEvent.Interrupted) }
                    DictationCapture(SPEECH_FORMAT) { micsOn-- }
                },
                loadModel = {
                    val words = Channel<DictationResult>(Channel.UNLIMITED)
                    val gate = CompletableDeferred<Unit>()
                    DictationModel(
                        start = { _, _ -> results += words; finishing += gate; words },
                        finish = { gate.await(); words.close() },
                        cancel = { words.close() },
                    )
                },
            ),
            StandardTestDispatcher(test.testScheduler),
        )
        val controller = DictationController(
            test.backgroundScope, { recorder }, { limit }, { problem },
            notice = { key, text, _ -> if (text == null) notices -= key else notices[key] = text },
            editDraft = { key, edit -> stored[key] = edit(stored[key].orEmpty()) },
        )

        fun run() = test.testScheduler.runCurrent()

        fun composer(key: String = "fix-auth", draft: String = ""): Composer = Composer(key, draft).also { controller.attach(it.dictation); run() }

        fun say(words: String, recording: Int = results.lastIndex) {
            results[recording].trySend(DictationResult(words, isFinal = true))
            run()
        }

        /** The last words are in. */
        fun land(recording: Int = finishing.lastIndex) {
            finishing[recording].complete(Unit)
            run()
        }

        fun hold(key: String = "fix-auth") {
            controller.pressBegan(key)
            run()
        }

        fun tap(key: String = "fix-auth") {
            controller.pressBegan(key)
            controller.pressLocked()
            run()
        }

        inner class Composer(key: String, var draft: String) {
            val sent = mutableListOf<Pair<String, DictationDelivery>>()
            var sends = true
            val dictation = DictationComposer(
                key, { draft }, { draft = it },
                send = { text, delivery -> (sends && text.isNotBlank()).also { if (it) sent += text to delivery } },
                haptic = { haptics += it },
            )
        }
    }

    private fun phone(limit: Int? = null, granted: Boolean = true, body: suspend Phone.() -> Unit) =
        runTest { Phone(this, limit, granted).body() }

    @Test fun lettingGoSendsTheDraftAndTheWords() = phone {
        val composer = composer(draft = "Looks good")
        hold()
        assertEquals(1, micsOn)
        assertEquals(Phase.Recording, controller.live?.phase)
        say("merge it.")
        assertEquals("Nothing is drawn or drafted while it records", "Looks good", composer.draft)
        controller.pressReleased()
        run()
        assertEquals(0, micsOn)
        assertTrue(composer.sent.isEmpty())
        land()
        assertEquals(listOf("Looks good merge it." to DictationDelivery.Default), composer.sent)
        assertEquals("", composer.draft)
        assertNull(controller.live)
    }

    @Test fun aTapRecordsHandsFreeAndStopFillsTheDraft() = phone {
        val composer = composer(draft = "Looks good ")
        tap()
        assertTrue(controller.live!!.hold.isLocked)
        controller.pressReleased()
        assertEquals("A late lift does nothing once hands-free", Phase.Recording, controller.live?.phase)
        say("merge it.")
        controller.stop()
        land()
        assertEquals("Looks good merge it.", composer.draft)
        assertTrue(composer.sent.isEmpty())
    }

    @Test fun slidingUpAndLettingGoLocks() = phone {
        composer()
        hold()
        controller.pressArmed(HoldArm.Lock)
        controller.pressReleased()
        assertTrue(controller.live!!.hold.isLocked)
        assertEquals("The bar knows it was slid open", HoldArm.Lock, controller.live!!.hold.armed)
        assertEquals(1, micsOn)
    }

    @Test fun slidingLeftAndLettingGoKeepsTheDraftAsItWas() = phone {
        val composer = composer(draft = "Looks good")
        hold()
        say("never mind")
        controller.pressArmed(HoldArm.Cancel)
        controller.pressReleased()
        run()
        assertNull(controller.live)
        assertEquals(0, micsOn)
        assertEquals("Looks good", composer.draft)
        assertTrue(composer.sent.isEmpty())
    }

    @Test fun theSystemTakingTheTouchNeverSends() = phone {
        val composer = composer()
        hold()
        controller.pressInterrupted()
        run()
        assertTrue(controller.live!!.hold.isLocked)
        assertEquals(1, micsOn)
        assertTrue(composer.sent.isEmpty())
    }

    @Test fun lettingGoWhileThePermissionIsAskedForGoesOnHandsFree() = phone(granted = false) {
        composer()
        hold()
        assertEquals(Phase.Preparing, controller.live?.phase)
        controller.pressReleased()
        assertTrue(controller.live!!.hold.isLocked)
        permission.complete(true)
        run()
        assertEquals(Phase.Recording, controller.live?.phase)
        assertEquals(1, micsOn)
    }

    @Test fun aRefusedMicrophoneSaysSo() = phone(granted = false) {
        val composer = composer(draft = "Looks good")
        tap()
        permission.complete(false)
        run()
        assertNull(controller.live)
        assertEquals(DictationError.MicrophoneDenied().message, notices["fix-auth"])
        assertEquals("Looks good", composer.draft)
    }

    @Test fun sendFromTheBarSteersWhenAsked() = phone {
        val composer = composer()
        tap()
        say("use the old API")
        controller.send(DictationDelivery.Steer)
        land()
        assertEquals(listOf("use the old API" to DictationDelivery.Steer), composer.sent)
    }

    @Test fun sendAfterStopStillSends() = phone {
        val composer = composer()
        tap()
        say("merge it.")
        controller.stop()
        run()
        controller.send(DictationDelivery.Default)
        land()
        assertEquals(listOf("merge it." to DictationDelivery.Default), composer.sent)
    }

    @Test fun pressingAgainWhileTheLastOneFinishesRecordsTheNext() = phone {
        val composer = composer(draft = "First:")
        hold()
        say("run the tests")
        controller.pressReleased()
        run()
        hold()
        assertEquals(1, micsOn)
        say("then push")
        assertTrue(composer.sent.isEmpty())
        land(recording = 0)
        assertEquals(listOf("First: run the tests" to DictationDelivery.Default), composer.sent)
        assertNotNull("The second one records on", controller.live)
        controller.pressReleased()
        run()
        land(recording = 1)
        assertEquals("then push", composer.sent.last().first)
    }

    @Test fun nothingIsSentFromTheBackground() = phone {
        val composer = composer()
        hold()
        say("merge it.")
        controller.pressReleased()
        run()
        controller.enteredBackground()
        land()
        assertTrue(composer.sent.isEmpty())
        assertEquals("merge it.", composer.draft)
    }

    @Test fun aRecordingGoesOnInTheBackground() = phone {
        composer()
        tap()
        controller.enteredBackground()
        run()
        assertEquals(1, micsOn)
        assertEquals(Phase.Recording, controller.live?.phase)
    }

    @Test fun aMessageThatCannotBeSentWaitsInTheDraft() = phone {
        val composer = composer(draft = "Looks good")
        composer.sends = false
        hold()
        say("merge it.")
        controller.pressReleased()
        run()
        land()
        assertEquals("Looks good merge it.", composer.draft)
    }

    @Test fun aCallEndsItIntoTheDraft() = phone {
        val composer = composer()
        hold()
        say("merge it.")
        interrupt()
        run()
        land()
        assertEquals("merge it.", composer.draft)
        assertTrue(composer.sent.isEmpty())
        assertNull(controller.live)
    }

    @Test fun leavingTheSessionKeepsTheWordsInItsDraft() = phone {
        stored["fix-auth"] = "Looks good"
        val composer = composer(draft = "Looks good")
        tap()
        say("merge it.")
        controller.detach(composer.dictation)
        run()
        assertEquals(0, micsOn)
        land()
        assertEquals("Looks good merge it.", stored["fix-auth"])
        assertTrue(composer.sent.isEmpty())
    }

    @Test fun closingNewSessionDropsTheRecording() = phone {
        val composer = composer(DictationText.NEW_SESSION)
        tap(DictationText.NEW_SESSION)
        controller.detach(composer.dictation)
        run()
        assertNull(controller.live)
        assertEquals(0, micsOn)
        assertTrue(stored.isEmpty())
    }

    @Test fun textTypedMeanwhileStaysAheadOfTheWords() = phone {
        val composer = composer(draft = "Looks")
        tap()
        composer.draft = "Looks great,"
        say("merge it.")
        controller.stop()
        land()
        assertEquals("Looks great, merge it.", composer.draft)
    }

    @Test fun aComputersRecordingStopsAtItsLimit() = phone(limit = 60) {
        val composer = composer()
        tap()
        say("merge it.")
        test.testScheduler.advanceTimeBy(59_999)
        assertEquals(Phase.Recording, controller.live?.phase)
        test.testScheduler.advanceTimeBy(2)
        assertEquals(DictationText.MINUTE_LIMIT, notices["fix-auth"])
        land()
        assertEquals("merge it.", composer.draft)
    }

    @Test fun aProblemIsSaidBeforeTheMicStarts() = phone {
        composer()
        problem = "Choose a computer in Settings → Voice."
        tap()
        assertNull(controller.live)
        assertEquals(0, micsOn)
        assertEquals(problem, notices["fix-auth"])
        problem = null
        tap()
        assertNull("The next recording clears it", notices["fix-auth"])
    }

    @Test fun shuttingDownTurnsTheMicOff() = phone {
        composer()
        tap()
        controller.shutdown()
        run()
        assertEquals(0, micsOn)
        assertNull(controller.live)
    }
}

/** A computer transcribes the whole recording once it stops. */
class TranscribedAtTheEndTests {
    private fun buffer(count: Int, value: Short) = DictationBuffer(ShortArray(count) { value }, SPEECH_FORMAT)

    @Test fun theComputerGetsEverythingHeard() = runTest {
        var heard = ByteArray(0)
        val model = DictationEngines.transcribedAtTheEnd { heard = it; " merge it. " }
        val input = DictationInput()
        input.append(buffer(100, 1))
        val results = model.start(input, SPEECH_FORMAT)
        input.append(buffer(100, 2))
        input.end()
        model.finish()
        assertEquals(400, heard.size)
        assertEquals(1, heard[0].toInt())
        assertEquals(2, heard[200].toInt())
        assertEquals(DictationResult(" merge it. ", isFinal = true), results.receive())
        assertTrue(results.receiveCatching().isClosed)
    }

    @Test fun itsFailureEndsTheWords() = runTest {
        val model = DictationEngines.transcribedAtTheEnd { error("That computer is busy.") }
        val results = model.start(DictationInput(), SPEECH_FORMAT)
        model.finish()
        assertEquals("That computer is busy.", results.receiveCatching().exceptionOrNull()?.message)
    }

    @Test fun neverMoreThanAMinute() = runTest {
        var size = 0
        val model = DictationEngines.transcribedAtTheEnd { size = it.size; "" }
        val input = DictationInput()
        model.start(input, SPEECH_FORMAT)
        repeat(61) { input.append(buffer(16_000, 1)) }
        model.finish()
        assertEquals(16_000 * 2 * 60, size)
    }
}
