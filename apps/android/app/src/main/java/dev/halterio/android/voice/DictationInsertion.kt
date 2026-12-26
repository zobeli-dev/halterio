package dev.halterio.android.voice

/**
 * Where dictated words go (docs/design/mobile-app.md §4.11): the same rules
 * on both phones. A dictation captures its composer and draft when recording
 * starts; the words are added only if both are still what they were.
 */
data class DictationToken(
    /** The session id, or [NEW_SESSION] for New session. */
    val composerKey: String,
    /** The composer's text when recording started. */
    val draft: String,
) {
    /** What happens to [transcript] given the composer as it is now (null: no composer on screen). */
    fun resolve(currentKey: String?, currentDraft: String?, transcript: String): DictationOutcome {
        if (currentKey != composerKey || currentDraft != draft) return DictationOutcome.Stale
        val words = transcript.trim()
        if (words.isEmpty()) return DictationOutcome.Empty
        return DictationOutcome.Inserted(join(draft, words))
    }

    companion object {
        const val NEW_SESSION = "new"

        /** Draft and words with one space between them, none when the draft already ends in whitespace. */
        fun join(draft: String, words: String): String = when {
            draft.isEmpty() -> words
            draft.last().isWhitespace() -> draft + words
            else -> "$draft $words"
        }
    }
}

sealed interface DictationOutcome {
    /** The composer's new text. */
    data class Inserted(val draft: String) : DictationOutcome

    /** The session or the draft changed while it recorded: the words are dropped, the draft kept. */
    data object Stale : DictationOutcome

    /** Nothing was said. */
    data object Empty : DictationOutcome

    /** The line shown under the composer, if any. */
    val notice: String?
        get() = when (this) {
            is Inserted -> null
            Stale -> VoiceText.STALE
            Empty -> VoiceText.EMPTY
        }
}

/** Voice mode's words, the same on iOS. */
object VoiceText {
    const val STALE = "Your draft changed, so the dictation wasn’t added."
    const val EMPTY = "No speech heard. Your draft is unchanged."
    const val MICROPHONE_DENIED = "Halterio can’t use the microphone. Allow it in Settings."
    const val ON_DEVICE_UNAVAILABLE = "On-device speech recognition isn’t available on this phone. Choose a computer in Settings → Voice."
    const val CHOOSE_COMPUTER = "Choose a computer in Settings → Voice."
    fun offline(name: String) = "$name is offline. Choose another computer in Settings → Voice."

    const val THIS_PHONE_DETAIL = "Speech is recognized on this phone. Nothing leaves it."
    const val COMPUTER_DETAIL = "The recording goes to that computer over your Halterio connection, is transcribed there, and isn’t kept."
    const val COMPUTER_FOOTER = "The computer needs the speech model, downloaded in Halterio’s Settings → Voice on that computer."

    /** The demo's scripted dictation. */
    const val DEMO_WORDS = "Also check that the token refresh still works after sign-out."
    const val DEMO_MODEL_MISSING = "The speech model isn’t downloaded on that computer. Download it there in Settings → Voice."
    const val DEMO_NO_APP = "That computer can’t transcribe: it needs the Halterio desktop app, with the speech model downloaded in Settings → Voice."
    const val NEEDS_UPDATE = "Update Halterio on that computer to transcribe there."
}
