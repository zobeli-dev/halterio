package dev.halterio.android.voice

import android.content.Context
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue

/** Where speech becomes text (Settings → Voice). */
enum class VoiceMode(val wire: String, val title: String) {
    /** On-device recognition; nothing leaves the phone. The default. */
    ThisPhone("thisPhone", "This phone"),

    /** A computer of the person's transcribes the recording with its speech model. */
    Computer("computer", "Another computer");

    companion object {
        fun of(wire: String?): VoiceMode = entries.firstOrNull { it.wire == wire } ?: ThisPhone
    }
}

/** A few strings on the phone: SharedPreferences in the app, a map in tests and the demo. */
interface VoicePreferences {
    fun string(key: String): String?
    fun set(key: String, value: String?)

    class Memory(private val values: MutableMap<String, String> = mutableMapOf()) : VoicePreferences {
        override fun string(key: String): String? = values[key]
        override fun set(key: String, value: String?) {
            if (value == null) values.remove(key) else values[key] = value
        }
    }

    class Shared(context: Context) : VoicePreferences {
        private val prefs = context.getSharedPreferences("voice", Context.MODE_PRIVATE)
        override fun string(key: String): String? = prefs.getString(key, null)
        override fun set(key: String, value: String?) {
            prefs.edit().apply { if (value == null) remove(key) else putString(key, value) }.apply()
        }
    }
}

/**
 * The phone's voice choice, kept on the phone. The chosen computer's name is
 * kept too, so a computer that left the list can still be named.
 */
class VoiceSettings(private val prefs: VoicePreferences) {
    var mode by mutableStateOf(VoiceMode.of(prefs.string(MODE)))
        private set
    var computerId by mutableStateOf(prefs.string(COMPUTER_ID))
        private set
    var computerName by mutableStateOf(prefs.string(COMPUTER_NAME))
        private set

    fun choose(mode: VoiceMode) {
        this.mode = mode
        prefs.set(MODE, mode.wire)
    }

    fun chooseComputer(id: String, name: String) {
        computerId = id
        computerName = name
        prefs.set(COMPUTER_ID, id)
        prefs.set(COMPUTER_NAME, name)
    }

    private companion object {
        const val MODE = "voice.mode"
        const val COMPUTER_ID = "voice.computerId"
        const val COMPUTER_NAME = "voice.computerName"
    }
}
