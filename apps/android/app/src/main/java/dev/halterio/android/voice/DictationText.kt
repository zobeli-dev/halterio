package dev.halterio.android.voice

/** Where dictated words go (docs/design/mobile-app.md §4.11): the same rules on both phones. */
object DictationText {
    /** New session's composer; a session's is its id. */
    const val NEW_SESSION = "new"

    const val MINUTE_LIMIT = "Stopped after a minute, the most another computer transcribes at once."

    /** Draft and words with one space between them, none when the draft already ends in whitespace. */
    fun join(draft: String, words: String): String {
        val said = words.trim()
        return when {
            said.isEmpty() -> draft
            draft.isEmpty() -> said
            draft.last().isWhitespace() -> draft + said
            else -> "$draft $said"
        }
    }
}

/** Voice mode's words, the same on iOS. */
object VoiceText {
    const val MICROPHONE_DENIED = "Halterio can’t use the microphone. Allow it in Settings."
    const val MICROPHONE_FAILED = "Couldn’t start the microphone."
    const val ON_DEVICE_UNAVAILABLE = "On-device speech recognition isn’t available on this phone. Choose a computer in Settings → Voice."
    const val LANGUAGE_UNAVAILABLE = "This phone can’t recognize your language on its own yet. Choose a computer in Settings → Voice."
    const val RECOGNIZER_FAILED = "Couldn’t transcribe that."
    const val COMPUTER_TIMED_OUT = "That computer took too long to transcribe. Try again."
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
