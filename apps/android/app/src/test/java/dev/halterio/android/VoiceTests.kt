package dev.halterio.android

import dev.halterio.android.model.DemoBackend
import dev.halterio.android.model.LinkState
import dev.halterio.android.voice.DictationOutcome
import dev.halterio.android.voice.DictationToken
import dev.halterio.android.voice.Pcm
import dev.halterio.android.voice.VoiceMode
import dev.halterio.android.voice.VoiceModel
import dev.halterio.android.voice.VoicePreferences
import dev.halterio.android.voice.VoiceSettings
import dev.halterio.android.voice.VoiceText
import dev.halterio.android.voice.Wav
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.test.StandardTestDispatcher
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertThrows
import org.junit.Test
import java.io.ByteArrayOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.time.Instant

/** Phone voice mode: where dictated words go, the phone's choice, and the debug WAV feed. */
class VoiceTests {
    // Insertion rules (the same on iOS)

    private val session = DictationToken("fix-auth", "")

    @Test fun wordsFillAnEmptyDraft() {
        assertEquals(DictationOutcome.Inserted("Check the logs."), session.resolve("fix-auth", "", "Check the logs."))
    }

    @Test fun wordsJoinTheDraftWithOneSpace() {
        val token = DictationToken("fix-auth", "Run the tests.")
        assertEquals(DictationOutcome.Inserted("Run the tests. Then push."), token.resolve("fix-auth", "Run the tests.", "Then push."))
    }

    @Test fun aDraftEndingInWhitespaceGetsNoExtraSpace() {
        val spaced = DictationToken("new", "Run the tests. ")
        assertEquals(DictationOutcome.Inserted("Run the tests. Then push."), spaced.resolve("new", "Run the tests. ", "Then push."))
        val newline = DictationToken("new", "Steps:\n")
        assertEquals(DictationOutcome.Inserted("Steps:\nThen push."), newline.resolve("new", "Steps:\n", "Then push."))
    }

    @Test fun wordsAreTrimmed() {
        assertEquals(DictationOutcome.Inserted("a b"), DictationToken("x", "a").resolve("x", "a", "  b \n"))
    }

    @Test fun nothingSaidKeepsTheDraft() {
        val token = DictationToken("x", "draft")
        assertEquals(DictationOutcome.Empty, token.resolve("x", "draft", ""))
        assertEquals(DictationOutcome.Empty, token.resolve("x", "draft", "  \n\t"))
        assertEquals(VoiceText.EMPTY, DictationOutcome.Empty.notice)
    }

    @Test fun anotherSessionDropsTheWords() {
        assertEquals(DictationOutcome.Stale, session.resolve("other", "", "Words."))
        assertEquals(DictationOutcome.Stale, DictationToken("new", "").resolve("fix-auth", "", "Words."))
        // No composer on screen at all.
        assertEquals(DictationOutcome.Stale, session.resolve(null, null, "Words."))
        assertEquals(VoiceText.STALE, DictationOutcome.Stale.notice)
    }

    @Test fun aChangedDraftDropsTheWords() {
        val token = DictationToken("fix-auth", "Run the tests")
        assertEquals(DictationOutcome.Stale, token.resolve("fix-auth", "Run the tests now", "Then push."))
        assertEquals(DictationOutcome.Stale, token.resolve("fix-auth", "", "Then push."))
        // Stale wins over empty: the person changed something either way.
        assertEquals(DictationOutcome.Stale, token.resolve("fix-auth", "x", ""))
        assertNull(DictationOutcome.Inserted("x").notice)
    }

    // Settings → Voice, kept on the phone

    @Test fun thisPhoneIsTheDefault() {
        val settings = VoiceSettings(VoicePreferences.Memory())
        assertEquals(VoiceMode.ThisPhone, settings.mode)
        assertNull(settings.computerId)
        assertEquals(VoiceMode.ThisPhone, VoiceSettings(VoicePreferences.Memory(mutableMapOf("voice.mode" to "bogus"))).mode)
    }

    @Test fun theChoiceSurvivesARestart() {
        val stored = mutableMapOf<String, String>()
        VoiceSettings(VoicePreferences.Memory(stored)).apply {
            choose(VoiceMode.Computer)
            chooseComputer("studio", "Studio")
        }
        val again = VoiceSettings(VoicePreferences.Memory(stored))
        assertEquals(VoiceMode.Computer, again.mode)
        assertEquals("studio", again.computerId)
        assertEquals("Studio", again.computerName)
        again.choose(VoiceMode.ThisPhone)
        // Back to the phone keeps the computer for next time.
        val third = VoiceSettings(VoicePreferences.Memory(stored))
        assertEquals(VoiceMode.ThisPhone, third.mode)
        assertEquals("studio", third.computerId)
    }

    // What stops a recording before it starts

    private fun voice(): VoiceModel {
        val workspace = DemoBackend.makeWorkspace(speed = 0.0, scope = CoroutineScope(StandardTestDispatcher()))
        return VoiceModel.demo(workspace)
    }

    @Test fun aComputerMustBeChosenAndOnline() {
        val voice = voice()
        assertNull(voice.precheck())
        voice.settings.choose(VoiceMode.Computer)
        assertEquals(VoiceText.CHOOSE_COMPUTER, voice.precheck())
        voice.settings.chooseComputer("studio", "Studio")
        assertNull(voice.precheck())
        voice.settings.chooseComputer("build-box", "build-box")
        assertEquals("build-box is offline. Choose another computer in Settings → Voice.", voice.precheck())
        // Gone from the list: still named.
        voice.settings.chooseComputer("gone", "Old Mac")
        assertEquals(VoiceText.offline("Old Mac"), voice.precheck())
    }

    @Test fun computersSayWhetherTheyCanTranscribe() {
        val voice = voice()
        val studio = voice.computers.first { it.id == "studio" }
        val buildBox = voice.computers.first { it.id == "build-box" }
        assertEquals("Offline", voice.status(buildBox))
        assertEquals("Checking…", voice.status(studio))
        assertEquals("Offline", voice.status(studio.copy(link = LinkState.Offline(Instant.now()))))
    }

    // The debug WAV feed

    private fun wav(rate: Int, channels: Int, frames: ShortArray): ByteArray {
        val data = ByteBuffer.allocate(frames.size * 2).order(ByteOrder.LITTLE_ENDIAN)
        frames.forEach { data.putShort(it) }
        val out = ByteArrayOutputStream()
        val header = ByteBuffer.allocate(44).order(ByteOrder.LITTLE_ENDIAN)
        header.put("RIFF".toByteArray()).putInt(36 + data.capacity()).put("WAVE".toByteArray())
        header.put("fmt ".toByteArray()).putInt(16).putShort(1).putShort(channels.toShort()).putInt(rate)
            .putInt(rate * channels * 2).putShort((channels * 2).toShort()).putShort(16)
        header.put("data".toByteArray()).putInt(data.capacity())
        out.write(header.array())
        out.write(data.array())
        return out.toByteArray()
    }

    @Test fun sixteenKilohertzMonoPassesThrough() {
        val samples = shortArrayOf(0, 1000, -1000, 32767, -32767)
        val pcm = Wav.toPcm16Mono(wav(16_000, 1, samples))
        val expected = ByteBuffer.allocate(samples.size * 2).order(ByteOrder.LITTLE_ENDIAN).apply { samples.forEach { putShort(it) } }.array()
        assertArrayEquals(expected, pcm)
    }

    @Test fun stereoAt48KilohertzBecomesMonoAt16() {
        // One second of stereo: left 3000, right 1000.
        val frames = ShortArray(48_000 * 2) { if (it % 2 == 0) 3000 else 1000 }
        val pcm = Wav.toPcm16Mono(wav(48_000, 2, frames))
        assertEquals(Pcm.BYTES_PER_SECOND, pcm.size)
        val first = ByteBuffer.wrap(pcm).order(ByteOrder.LITTLE_ENDIAN).getShort(0).toInt()
        assertEquals(2000.0, first.toDouble(), 2.0)
    }

    @Test fun theFeedStopsAtAMinute() {
        val pcm = Wav.toPcm16Mono(wav(8_000, 1, ShortArray(8_000 * 61)))
        assertEquals(Pcm.MAX_BYTES, pcm.size)
        assertEquals(Pcm.BYTES_PER_SECOND / 2, Pcm.prefix(pcm, 500).size)
        assertEquals(Pcm.MAX_BYTES, Pcm.prefix(pcm, 120_000).size)
        // Whole samples only.
        assertEquals(0, Pcm.prefix(pcm, 33).size % 2)
    }

    @Test fun notAWavFileIsRefused() {
        assertThrows(Wav.Invalid::class.java) { Wav.toPcm16Mono("hello there, not audio".toByteArray()) }
    }
}
