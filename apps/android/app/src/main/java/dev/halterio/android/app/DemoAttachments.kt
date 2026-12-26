package dev.halterio.android.app

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Shader
import dev.halterio.android.model.Attachments
import dev.halterio.android.model.DraftAttachment
import dev.halterio.android.model.TranscriptEntry
import dev.halterio.android.model.Workspace
import java.io.ByteArrayOutputStream

/** Pictures and files for the demo's attachment screens, drawn here so nothing is bundled. */
object DemoAttachments {
    private fun picture(width: Int, height: Int, from: Int, to: Int, bars: Int): ByteArray {
        val bitmap = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
        val canvas = Canvas(bitmap)
        canvas.drawRect(0f, 0f, width.toFloat(), height.toFloat(), Paint().apply {
            shader = LinearGradient(0f, 0f, width.toFloat(), height.toFloat(), from, to, Shader.TileMode.CLAMP)
        })
        // A few "UI" bars, so it reads as a screenshot.
        val bar = Paint().apply { color = 0x55FFFFFF }
        for (i in 0 until bars) {
            val top = height * (0.18f + i * 0.14f)
            canvas.drawRoundRect(width * 0.1f, top, width * (0.9f - i * 0.12f), top + height * 0.07f, 18f, 18f, bar)
        }
        return ByteArrayOutputStream().also { bitmap.compress(Bitmap.CompressFormat.PNG, 100, it) }.toByteArray()
    }

    private fun drafts(): List<DraftAttachment> = listOf(
        DraftAttachment("demo-1", "login-error.png", "image/png", picture(720, 1280, 0xFF3B3E4F.toInt(), 0xFFFF9F23.toInt(), 4)),
        DraftAttachment("demo-2", "image-2.jpg", "image/jpeg", picture(1080, 720, 0xFF1E3A5F.toInt(), 0xFF7CB7FF.toInt(), 3)),
        DraftAttachment("demo-3", "auth-trace.log", "text/plain", ByteArray(48_213) { 'x'.code.toByte() }),
    )

    /** Files in New session's draft. */
    fun seedDraft(workspace: Workspace, key: String) {
        workspace.attachments = workspace.attachments + (key to drafts())
    }

    /** Files in a session's draft, and a sent message with two pictures and a file. */
    fun seed(workspace: Workspace, threadId: String) {
        seedDraft(workspace, threadId)
        val sent = listOf("/Users/demo/.halterio/uploads/3f2a91c0-screenshot.png", "/Users/demo/.halterio/uploads/9c1e44ab-image-1.jpg")
        workspace.attachmentImages = workspace.attachmentImages +
            (sent[0] to picture(720, 1280, 0xFF2E303D.toInt(), 0xFFA78BFA.toInt(), 5)) +
            (sent[1] to picture(1080, 720, 0xFF433E38.toInt(), 0xFFFDBA0C.toInt(), 2))
        val paths = sent + "/Users/demo/.halterio/uploads/77b0d2e1-har-export.json"
        val text = Attachments.split(Attachments.withAttachments("The refresh fails after the login screen. Here’s what I see.", paths)).text
        workspace.append(TranscriptEntry.User("u-files", text, paths), threadId)
    }
}
