package dev.halterio.android

import org.junit.Assert.assertTrue
import org.junit.Test
import java.io.File

/**
 * UI copy uses curly apostrophes (“Couldn’t”, “isn’t”). Scans the app's Kotlin
 * sources for a straight one between letters inside a string literal. Allowed:
 * the demo's agent replies and the prompts sent to agents (what an agent
 * writes), generated bindings, comments and log lines.
 */
class CopyStyleTests {
    private val allowedFiles = setOf("DemoBackend.kt", "PullRequestHandoff.kt")
    private val literal = Regex("\"((?:[^\"\\\\\\n]|\\\\.)*)\"")
    private val straight = Regex("[A-Za-z]'[A-Za-z]")

    @Test fun uiStringsUseCurlyApostrophes() {
        // Gradle runs unit tests in the module directory (apps/android/app).
        val sources = File("src/main/java").absoluteFile
        val files = sources.walkTopDown().filter { it.extension == "kt" && "/ffi/" !in it.path && it.name !in allowedFiles }.toList()
        assertTrue("the sources weren’t found at $sources", files.size > 50)
        val found = files.flatMap { file ->
            file.readLines().withIndex().flatMap { (index, line) ->
                val trimmed = line.trim()
                if (trimmed.startsWith("//") || trimmed.startsWith("*") || "Log." in line || "log." in line) {
                    emptyList()
                } else {
                    literal.findAll(line).filter { straight.containsMatchIn(it.groupValues[1]) }.map { "${file.name}:${index + 1}: ${it.value}" }.toList()
                }
            }
        }
        assertTrue("straight apostrophes in UI strings:\n" + found.joinToString("\n"), found.isEmpty())
    }
}
