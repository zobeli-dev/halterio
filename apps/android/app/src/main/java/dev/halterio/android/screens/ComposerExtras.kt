package dev.halterio.android.screens

import android.Manifest
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.net.Uri
import android.provider.OpenableColumns
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.PickVisualMediaRequest
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.Image
import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.InsertDriveFile
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.Image
import androidx.compose.material.icons.rounded.PhotoCamera
import androidx.compose.material.icons.rounded.PhotoLibrary
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.core.content.ContextCompat
import androidx.core.content.FileProvider
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.hitArea
import dev.halterio.android.design.Palette
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.Attachments
import dev.halterio.android.model.DraftAttachment
import dev.halterio.android.model.SlashCommands
import dev.halterio.android.model.SlashPlace
import dev.halterio.android.model.SlashRow
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.UUID

/** Picked files read into memory, HEIC and other unreadable images turned into JPEG. Off the main thread. */
object AttachmentReader {
    data class Result(val files: List<DraftAttachment>, val problem: String?)

    suspend fun read(context: Context, uris: List<Uri>, firstIndex: Int): Result = withContext(Dispatchers.IO) {
        val files = mutableListOf<DraftAttachment>()
        var problem: String? = null
        uris.forEachIndexed { i, uri ->
            val resolver = context.contentResolver
            var name: String? = null
            var size: Long? = null
            runCatching {
                resolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
                    if (c.moveToFirst()) {
                        c.getColumnIndex(OpenableColumns.DISPLAY_NAME).takeIf { it >= 0 && !c.isNull(it) }?.let { name = c.getString(it) }
                        c.getColumnIndex(OpenableColumns.SIZE).takeIf { it >= 0 && !c.isNull(it) }?.let { size = c.getLong(it) }
                    }
                }
            }
            val known = size
            if (known != null) Attachments.problem(name, known)?.let { problem = problem ?: it; return@forEachIndexed }
            val bytes = runCatching {
                resolver.openInputStream(uri)?.use { input ->
                    // Never more than one byte past the cap: a bigger file is refused, not read.
                    val out = ByteArrayOutputStream()
                    val buffer = ByteArray(64 * 1024)
                    var total = 0L
                    while (true) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        total += n
                        if (total > Attachments.MAX_BYTES) return@use null
                        out.write(buffer, 0, n)
                    }
                    out.toByteArray()
                }
            }.getOrNull()
            if (bytes == null) {
                problem = problem ?: if (known == null) Attachments.problem(name, Attachments.MAX_BYTES + 1) else "Couldn’t read ${name ?: "that file"}."
                return@forEachIndexed
            }
            Attachments.problem(name, bytes.size.toLong())?.let { problem = problem ?: it; return@forEachIndexed }
            var type = resolver.getType(uri) ?: guessType(name)
            var data: ByteArray = bytes
            if (Attachments.needsJpeg(type, name)) {
                // Agents can't read HEIC: the phone's own decoder makes it a JPEG.
                val bitmap = runCatching { BitmapFactory.decodeByteArray(bytes, 0, bytes.size) }.getOrNull()
                if (bitmap != null) {
                    data = ByteArrayOutputStream().also { bitmap.compress(Bitmap.CompressFormat.JPEG, 90, it) }.toByteArray()
                    type = "image/jpeg"
                    bitmap.recycle()
                }
            }
            files += DraftAttachment(UUID.randomUUID().toString(), Attachments.name(name, type, firstIndex + i), type, data)
        }
        Result(files, problem)
    }

    private fun guessType(name: String?): String {
        val ext = name?.substringAfterLast('.', "")?.lowercase().orEmpty()
        return android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(ext) ?: "application/octet-stream"
    }

    /** A small bitmap of an image's bytes, for chips and thumbnails. */
    fun thumbnail(bytes: ByteArray, maxPx: Int): ImageBitmap? = runCatching {
        val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
        var sample = 1
        while (bounds.outWidth / (sample * 2) >= maxPx && bounds.outHeight / (sample * 2) >= maxPx) sample *= 2
        BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sample })?.asImageBitmap()
    }.getOrNull()
}

/**
 * The composer's "+": Photos (the system Photo Picker), Camera, Files, and Slash
 * command, which starts the draft with `/` and opens the "/" list. While dictating,
 * [cancel] makes it the × that drops the recording.
 */
@Composable
fun AttachButton(key: String, cancel: (() -> Unit)? = null, onSlash: () -> Unit) {
    val context = LocalContext.current
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    var open by remember { mutableStateOf(false) }
    var cameraUri by remember { mutableStateOf<Uri?>(null) }

    fun add(uris: List<Uri>) {
        if (uris.isEmpty()) return
        scope.launch {
            val result = AttachmentReader.read(context, uris, workspace.attachments[key].orEmpty().size)
            workspace.notice(key, result.problem)
            workspace.attach(key, result.files)
        }
    }

    val photos = rememberLauncherForActivityResult(ActivityResultContracts.PickMultipleVisualMedia(Attachments.MAX_COUNT)) { add(it) }
    val documents = rememberLauncherForActivityResult(ActivityResultContracts.OpenMultipleDocuments()) { add(it) }
    val camera = rememberLauncherForActivityResult(ActivityResultContracts.TakePicture()) { taken ->
        val uri = cameraUri
        if (taken && uri != null) add(listOf(uri))
    }
    fun takePhoto() {
        val dir = File(context.cacheDir, "camera").apply { mkdirs() }
        val file = File(dir, "image-${System.currentTimeMillis()}.jpg")
        val uri = FileProvider.getUriForFile(context, "${context.packageName}.files", file)
        cameraUri = uri
        camera.launch(uri)
    }
    val cameraPermission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) { granted ->
        if (granted) takePhoto() else workspace.notice(key, "Allow Halterio to use the camera in Android’s settings to take a photo.")
    }

    val turn by animateFloatAsState(if (cancel != null) 45f else 0f, label = "attachTurn")
    Box {
        Box(
            Modifier.size(Metrics.minTarget).clip(CircleShape).semantics { contentDescription = if (cancel != null) "Cancel dictation" else "Add" }
                .clickable(role = Role.Button, onClickLabel = if (cancel != null) null else "Add files or a command") { if (cancel != null) cancel() else open = true },
            contentAlignment = Alignment.Center,
        ) {
            Box(Modifier.size(30.dp).background(Color.White.copy(alpha = 0.08f), CircleShape), contentAlignment = Alignment.Center) {
                Icon(Icons.Rounded.Add, null, tint = Palette.text, modifier = Modifier.size(18.dp).rotate(turn))
            }
        }
        HalterioMenu(open, { open = false }) {
            MenuItem("Photos", Icons.Rounded.PhotoLibrary) {
                open = false
                photos.launch(PickVisualMediaRequest(ActivityResultContracts.PickVisualMedia.ImageOnly))
            }
            MenuItem("Camera", Icons.Rounded.PhotoCamera) {
                open = false
                if (ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
                    takePhoto()
                } else {
                    cameraPermission.launch(Manifest.permission.CAMERA)
                }
            }
            MenuItem("Files", Icons.AutoMirrored.Rounded.InsertDriveFile) {
                open = false
                documents.launch(arrayOf("*/*"))
            }
            MenuItem("Slash command", Icons.Rounded.Terminal) {
                open = false
                onSlash()
            }
        }
    }
}

/** Image thumbnails and file chips over the text field, each with a remove ×. */
@Composable
fun AttachmentStrip(key: String, enabled: Boolean = true) {
    val workspace = LocalApp.current.workspace
    val files = workspace.attachments[key].orEmpty()
    if (files.isEmpty()) return
    Row(
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()).padding(top = 6.dp, end = 6.dp),
    ) {
        for (file in files) {
            Box {
                if (file.isImage) {
                    val thumb = remember(file.id) { AttachmentReader.thumbnail(file.bytes, 160) }
                    val shape = RoundedCornerShape(12.dp)
                    Box(Modifier.size(58.dp).clip(shape).background(Palette.input).border(1.dp, Palette.hairline, shape), contentAlignment = Alignment.Center) {
                        if (thumb != null) {
                            Image(thumb, file.name, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
                        } else {
                            Icon(Icons.Rounded.Image, file.name, tint = Palette.muted)
                        }
                    }
                } else {
                    FileChip(file.name, Attachments.sizeLabel(file.size.toLong()))
                }
                if (enabled) {
                    // Drawn at 22 dp, tapped within 48 dp.
                    Box(
                        Modifier.align(Alignment.TopEnd).offset(x = 6.dp, y = (-6).dp).hitArea(22.dp).clip(CircleShape)
                            .clickable(role = Role.Button, onClickLabel = "Remove ${file.name}") { workspace.detach(key, file.id) }
                            .semantics { contentDescription = "Remove ${file.name}" },
                        contentAlignment = Alignment.Center,
                    ) {
                        Box(
                            Modifier.size(22.dp).clip(CircleShape).background(Palette.popover).border(1.dp, Palette.edge, CircleShape),
                            contentAlignment = Alignment.Center,
                        ) { Icon(Icons.Rounded.Close, null, tint = Palette.text, modifier = Modifier.size(13.dp)) }
                    }
                }
            }
        }
    }
}

@Composable
private fun FileChip(name: String, detail: String?) {
    val shape = RoundedCornerShape(12.dp)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.heightIn(min = 58.dp).clip(shape).background(Palette.input).border(1.dp, Palette.hairline, shape).padding(horizontal = 12.dp),
    ) {
        Icon(Icons.AutoMirrored.Rounded.InsertDriveFile, null, tint = Palette.muted, modifier = Modifier.size(20.dp))
        Column {
            Text(name, style = ui(13.5f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.widthIn(max = 150.dp))
            if (detail != null) Text(detail, style = ui(12f), color = Palette.faint)
        }
    }
}

/** A failed send or a refused file, and upload progress. */
@Composable
fun ComposerStatus(key: String) {
    val workspace = LocalApp.current.workspace
    val progress = workspace.uploads[key]
    val notice = workspace.composerNotices[key]
    if (progress != null) {
        val files = workspace.attachments[key].orEmpty().size
        Column(verticalArrangement = Arrangement.spacedBy(6.dp), modifier = Modifier.fillMaxWidth()) {
            Text(
                "Uploading ${if (files == 1) "1 file" else "$files files"}… ${(progress * 100).toInt()}%",
                style = ui(12.5f), color = Palette.muted,
            )
            LinearProgressIndicator(
                progress = { progress }, color = Palette.accent, trackColor = Color.White.copy(alpha = 0.08f),
                modifier = Modifier.fillMaxWidth().clip(CircleShape),
            )
        }
    } else if (notice != null) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp), modifier = Modifier.fillMaxWidth()) {
            Text(notice, style = ui(12.5f), color = Palette.danger, modifier = Modifier.weight(1f))
            Icon(
                Icons.Rounded.Close, "Dismiss", tint = Palette.faint,
                modifier = Modifier.size(28.dp).clip(CircleShape).clickable(role = Role.Button) { workspace.notice(key, null) }.padding(6.dp),
            )
        }
    }
}

/**
 * The "/" list above the composer while the draft is a lone `/token`: the computer's
 * commands and skills, filtered as it's typed. Nothing when the computer is offline
 * or doesn't answer.
 */
@Composable
fun SlashSuggestions(draft: String, place: SlashPlace?, onDraft: (String) -> Unit) {
    val workspace = LocalApp.current.workspace
    val query = SlashCommands.query(draft) ?: return
    if (place == null) return
    val all by produceState<List<SlashRow>?>(null, place) { value = workspace.slashCommands(place) }
    val rows = SlashCommands.filter(all ?: return, query)
    if (rows.isEmpty()) return
    val shape = RoundedCornerShape(18.dp)
    LazyColumn(
        Modifier.fillMaxWidth().heightIn(max = 52.dp * 5).matteGlass(GlassTint.Flat, shape).clip(shape)
            .semantics { contentDescription = "Commands" },
        contentPadding = androidx.compose.foundation.layout.PaddingValues(vertical = 4.dp),
    ) {
        items(rows, key = { it.name }) { row ->
            Column(
                Modifier.fillMaxWidth().heightIn(min = 48.dp).clickable(role = Role.Button) { onDraft(SlashCommands.apply(draft, row)) }
                    .padding(horizontal = 16.dp, vertical = 7.dp),
                verticalArrangement = Arrangement.Center,
            ) {
                Row(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
                    Text(row.label, style = uiMono(14f, FontWeight.Medium), color = Palette.text)
                    row.inputHint?.let { Text(if (it.startsWith("<")) it else "<$it>", style = uiMono(12.5f), color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis) }
                    if (row.isSkill) Text("Skill", style = ui(11.5f, FontWeight.Medium), color = Palette.faint)
                }
                if (row.description.isNotEmpty()) {
                    Text(row.description, style = ui(12.5f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
        }
    }
}

/** A sent message's files: image thumbnails (fetched from the computer once) and file chips; an image opens full screen. */
@Composable
fun MessageAttachments(threadId: String, paths: List<String>) {
    var viewing by remember { mutableStateOf<String?>(null) }
    Row(
        horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.End),
        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
    ) {
        for (path in paths) {
            val name = Attachments.label(path)
            if (Attachments.isImagePath(path)) {
                val image = rememberAttachmentImage(threadId, path, 200)
                val shape = RoundedCornerShape(14.dp)
                Box(
                    Modifier.size(84.dp).clip(shape).background(Palette.input).border(1.dp, Palette.hairline, shape)
                        .clickable(role = Role.Image, onClickLabel = "Open $name") { viewing = path },
                    contentAlignment = Alignment.Center,
                ) {
                    if (image != null) Image(image, name, contentScale = ContentScale.Crop, modifier = Modifier.fillMaxSize())
                    else Icon(Icons.Rounded.Image, name, tint = Palette.muted)
                }
            } else {
                FileChip(name, null)
            }
        }
    }
    viewing?.let { path ->
        Dialog({ viewing = null }, DialogProperties(usePlatformDefaultWidth = false)) {
            val image = rememberAttachmentImage(threadId, path, 2048)
            Box(Modifier.fillMaxSize().background(Color.Black).clickable { viewing = null }, contentAlignment = Alignment.Center) {
                if (image != null) Image(image, Attachments.label(path), contentScale = ContentScale.Fit, modifier = Modifier.fillMaxSize())
                Box(
                    Modifier.align(Alignment.TopEnd).statusBarsPadding().padding(12.dp).size(Metrics.minTarget).clip(CircleShape)
                        .background(Color.White.copy(alpha = 0.12f)).clickable(role = Role.Button, onClickLabel = "Close") { viewing = null }
                        .semantics { contentDescription = "Close" },
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Rounded.Close, null, tint = Color.White) }
            }
        }
    }
}

@Composable
private fun rememberAttachmentImage(threadId: String, path: String, maxPx: Int): ImageBitmap? {
    val workspace = LocalApp.current.workspace
    val image by produceState<ImageBitmap?>(null, path, maxPx) {
        val bytes = workspace.attachmentImage(threadId, path) ?: return@produceState
        value = withContext(Dispatchers.Default) { AttachmentReader.thumbnail(bytes, maxPx) }
    }
    return image
}

/** Keeps the composer's focus request until its field is composed. */
@Composable
fun FocusOnRequest(requested: Boolean, requester: androidx.compose.ui.focus.FocusRequester, done: () -> Unit) {
    LaunchedEffect(requested) {
        if (!requested) return@LaunchedEffect
        runCatching { requester.requestFocus() }
        done()
    }
}
