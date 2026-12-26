package dev.halterio.android.screens

import android.Manifest
import android.content.ClipboardManager
import android.content.Context
import android.content.pm.PackageManager
import androidx.activity.compose.BackHandler
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.camera.core.CameraSelector
import androidx.camera.core.ImageAnalysis
import androidx.camera.core.ImageProxy
import androidx.camera.core.Preview
import androidx.camera.lifecycle.ProcessCameraProvider
import androidx.camera.view.PreviewView
import androidx.compose.animation.AnimatedContent
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ChevronLeft
import androidx.compose.material.icons.rounded.Close
import androidx.compose.material.icons.rounded.ContentPaste
import androidx.compose.material.icons.rounded.DesktopMac
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.rotate
import androidx.compose.ui.platform.LocalContext
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.content.ContextCompat
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.GlassIconButton
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.Palette
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.rememberHaptics
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.link.ffi.LinkException
import dev.halterio.android.link.ffi.fingerprint
import dev.halterio.android.link.describe
import dev.halterio.android.pairing.PairingCode
import dev.halterio.android.pairing.PairingOffer
import java.util.concurrent.Executors

private sealed interface PairStep {
    data object Scan : PairStep
    data object Code : PairStep
    /** A scanned, pasted or opened link: the computer's name and key first, pairing only on Pair (M-02). */
    data class Confirm(val offer: PairingOffer, val uri: String) : PairStep
    data class Offer(val offer: PairingOffer, val uri: String) : PairStep
    data class Typed(val code: PairingCode, val address: String) : PairStep
}

/**
 * Scan the host's QR code (or paste its link, or type its code), confirm the
 * computer's name and key, then wait while the person at the computer
 * approves this phone. A link opened from elsewhere (another app, a
 * transcript, a link held while the app was locked) shows the same
 * confirmation and never pairs by itself (M-02).
 */
@Composable
fun PairFlow(request: AppModel.PairingRequest) {
    val app = LocalApp.current
    // A link opened from elsewhere goes straight to its confirmation: deciding before
    // the first frame keeps the scanner (and its camera prompt) from showing at all.
    val initial = remember(request.id) { request.uri?.let(::readOffer) ?: (PairStep.Scan to null) }
    var step by remember(request.id) { mutableStateOf(initial.first) }
    var scanError by remember(request.id) { mutableStateOf(initial.second) }
    fun read(text: String) {
        val (next, error) = readOffer(text)
        scanError = error
        step = next
    }
    fun close() {
        app.pairing = null
    }
    BackHandler {
        when (step) {
            PairStep.Code -> step = PairStep.Scan
            else -> close()
        }
    }
    AnimatedContent(step, label = "pair") { current ->
        when (current) {
            PairStep.Scan -> ScanStep(scanError, ::read, { step = PairStep.Code }, ::close)
            PairStep.Code -> CodeStep({ code, address -> step = PairStep.Typed(code, address) }) { step = PairStep.Scan }
            is PairStep.Confirm -> ConfirmStep(current, { step = PairStep.Offer(current.offer, current.uri) }, ::close)
            is PairStep.Offer -> PairingStep(current, ::close) { step = PairStep.Scan }
            is PairStep.Typed -> PairingStep(current, ::close) { step = PairStep.Code }
        }
    }
}

/** A scanned or pasted link → its confirmation, or the scanner again with why it was refused. */
private fun readOffer(text: String): Pair<PairStep, String?> = when (val start = PairingOffer.start(text)) {
    is PairingOffer.Start.Confirm -> PairStep.Confirm(start.offer, start.uri) to null
    is PairingOffer.Start.Refused -> PairStep.Scan to start.message
}

/** M-02: which computer this link pairs with, before anything is sent to it. */
@Composable
private fun ConfirmStep(target: PairStep.Confirm, pair: () -> Unit, cancel: () -> Unit) {
    val hostFingerprint = remember(target) { runCatching { fingerprint(target.offer.hostKey) }.getOrNull() }
    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        modifier = Modifier.fillMaxSize().background(Palette.canvas).statusBarsPadding().navigationBarsPadding().padding(horizontal = 16.dp),
    ) {
        Spacer(Modifier.weight(1f))
        Box(
            Modifier.size(96.dp).background(Palette.panel, RoundedCornerShape(28.dp)).border(1.dp, Palette.edge, RoundedCornerShape(28.dp)),
            contentAlignment = Alignment.Center,
        ) { Icon(Icons.Rounded.DesktopMac, null, tint = Palette.text, modifier = Modifier.size(40.dp)) }
        Text(
            "Pair with ${target.offer.name}?", style = ui(24f, FontWeight.Bold), color = Palette.text, textAlign = TextAlign.Center,
            modifier = Modifier.padding(top = 22.dp, start = 24.dp, end = 24.dp),
        )
        Text(
            "Pair only if you started pairing on this computer yourself. It will be able to see and run what this phone sends it.",
            style = ui(15f), color = Palette.muted, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 8.dp, start = 30.dp, end = 30.dp),
        )
        if (hostFingerprint != null) {
            Text(
                hostFingerprint, style = uiMono(20f, FontWeight.Medium), color = Palette.text,
                modifier = Modifier.padding(top = 20.dp).background(Palette.panel, RoundedCornerShape(14.dp)).padding(horizontal = 18.dp, vertical = 12.dp),
            )
            Text(
                "Check that the computer shows the same key under Remote access.", style = ui(12.5f), color = Palette.faint,
                textAlign = TextAlign.Center, modifier = Modifier.padding(top = 8.dp, start = 24.dp, end = 24.dp),
            )
        }
        Spacer(Modifier.weight(1f))
        CapsuleButton("Pair", pair, Modifier.padding(bottom = 10.dp), kind = ButtonKind.Primary, height = 50.dp, expand = true)
        CapsuleButton("Cancel", cancel, Modifier.padding(bottom = 12.dp), kind = ButtonKind.Secondary, height = 50.dp, expand = true)
    }
}

@Composable
private fun ScanStep(error: String?, scanned: (String) -> Unit, enterCode: () -> Unit, close: () -> Unit) {
    val context = LocalContext.current
    val hasCamera = remember { context.packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY) }
    var granted by remember {
        mutableStateOf(ContextCompat.checkSelfPermission(context, Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED)
    }
    var denied by remember { mutableStateOf(false) }
    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestPermission()) {
        granted = it
        denied = !it
    }
    LaunchedEffect(Unit) { if (hasCamera && !granted) permission.launch(Manifest.permission.CAMERA) }

    Box(
        Modifier.fillMaxSize().background(
            Brush.radialGradient(listOf(Color(0xFF3B3E4F), Color(0xFF2B2D39), Color(0xFF21222C)), center = Offset.Unspecified, radius = 1400f),
        ),
    ) {
        if (hasCamera && granted) {
            QrScanner(scanned, Modifier.fillMaxSize())
            Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.25f)))
        }
        Column(Modifier.fillMaxSize().statusBarsPadding().navigationBarsPadding(), horizontalAlignment = Alignment.CenterHorizontally) {
            Row(Modifier.fillMaxWidth().padding(horizontal = 12.dp)) {
                GlassIconButton(Icons.Rounded.Close, "Close", GlassTint.Panel, onClick = close)
            }
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.padding(horizontal = 30.dp).padding(top = 20.dp),
            ) {
                Text("Pair a computer", style = ui(26f, FontWeight.Bold), color = Palette.text)
                Text(
                    buildAnnotatedString {
                        append("On the computer, open ")
                        withStyle(SpanStyle(fontWeight = FontWeight.SemiBold)) { append("Settings → Remote access → Start pairing") }
                        append(", or run")
                    },
                    style = ui(15f), color = Color(0xFFCFD2E2), textAlign = TextAlign.Center,
                )
                SelectionContainer {
                    Text(
                        "halterio remote pair", style = uiMono(13.5f, FontWeight.Medium), color = Palette.text,
                        modifier = Modifier.background(Color.Black.copy(alpha = 0.35f), RoundedCornerShape(6.dp)).padding(horizontal = 7.dp, vertical = 2.dp),
                    )
                }
            }
            Spacer(Modifier.weight(1f))
            Box(Modifier.size(250.dp), contentAlignment = Alignment.Center) {
                Viewfinder()
                val note = when {
                    !hasCamera -> "No camera here. Enter the code instead."
                    denied -> "Camera access is off. Allow it in Settings, or enter the code."
                    else -> null
                }
                if (note != null) Text(note, style = ui(14f), color = Palette.muted, textAlign = TextAlign.Center, modifier = Modifier.padding(30.dp))
            }
            Spacer(Modifier.weight(1f))
            Column(horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(14.dp), modifier = Modifier.padding(bottom = 24.dp)) {
                Text(
                    error ?: "The code works once and expires in 5 minutes.",
                    style = ui(13f, FontWeight.Medium), color = if (error == null) Color(0xFFBBBFD2) else Palette.danger,
                    textAlign = TextAlign.Center, modifier = Modifier.padding(horizontal = 30.dp),
                )
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier.clickable(role = Role.Button) {
                        val clipboard = context.getSystemService(Context.CLIPBOARD_SERVICE) as ClipboardManager
                        clipboard.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString()?.let(scanned)
                    }.padding(8.dp),
                ) {
                    Icon(Icons.Rounded.ContentPaste, null, tint = Color(0xFFCFD2E2), modifier = Modifier.size(16.dp))
                    Text("Paste pairing link", style = ui(14f, FontWeight.Medium), color = Color(0xFFCFD2E2))
                }
                Box(
                    Modifier.height(50.dp).matteGlass(GlassTint.Panel, CircleShape).clickable(role = Role.Button, onClick = enterCode)
                        .padding(horizontal = 26.dp),
                    contentAlignment = Alignment.Center,
                ) { Text("Enter code instead", style = ui(15.5f, FontWeight.SemiBold), color = Palette.text) }
            }
        }
    }
}

@Composable
private fun Viewfinder() {
    Canvas(Modifier.fillMaxSize()) {
        val arm = 44.dp.toPx()
        val curve = 18.dp.toPx()
        val stroke = Stroke(4.dp.toPx(), cap = StrokeCap.Round)
        for (corner in 0 until 4) {
            rotate(corner * 90f) {
                val path = Path().apply {
                    moveTo(0f, arm)
                    lineTo(0f, curve)
                    quadraticTo(0f, 0f, curve, 0f)
                    lineTo(arm, 0f)
                }
                drawPath(path, Palette.text, style = stroke)
            }
        }
    }
}

/** CameraX preview; frames are decoded with ZXing on a background thread. */
@Composable
private fun QrScanner(onCode: (String) -> Unit, modifier: Modifier) {
    val context = LocalContext.current
    val lifecycle = LocalLifecycleOwner.current
    val executor = remember { Executors.newSingleThreadExecutor() }
    var last by remember { mutableStateOf<String?>(null) }
    val previewView = remember { PreviewView(context).apply { scaleType = PreviewView.ScaleType.FILL_CENTER } }
    DisposableEffect(lifecycle) {
        val future = ProcessCameraProvider.getInstance(context)
        val reader = MultiFormatReader().apply { setHints(mapOf(DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE))) }
        future.addListener({
            val provider = future.get()
            val preview = Preview.Builder().build().also { it.surfaceProvider = previewView.surfaceProvider }
            val analysis = ImageAnalysis.Builder().setBackpressureStrategy(ImageAnalysis.STRATEGY_KEEP_ONLY_LATEST).build()
            analysis.setAnalyzer(executor) { image ->
                val text = image.use { decode(reader, it) }
                if (text != null) {
                    ContextCompat.getMainExecutor(context).execute {
                        if (text != last) {
                            last = text
                            onCode(text)
                        }
                    }
                }
            }
            runCatching {
                provider.unbindAll()
                provider.bindToLifecycle(lifecycle, CameraSelector.DEFAULT_BACK_CAMERA, preview, analysis)
            }
        }, ContextCompat.getMainExecutor(context))
        onDispose {
            runCatching { future.get().unbindAll() }
            executor.shutdown()
        }
    }
    AndroidView({ previewView }, modifier)
}

private fun decode(reader: MultiFormatReader, image: ImageProxy): String? {
    val plane = image.planes.firstOrNull() ?: return null
    val width = image.width
    val height = image.height
    val buffer = plane.buffer
    val rowStride = plane.rowStride
    val data = ByteArray(width * height)
    for (row in 0 until height) {
        buffer.position(row * rowStride)
        buffer.get(data, row * width, width)
    }
    val source = PlanarYUVLuminanceSource(data, width, height, 0, 0, width, height, false)
    return try {
        reader.decodeWithState(BinaryBitmap(HybridBinarizer(source))).text
    } catch (error: Exception) {
        null
    } finally {
        reader.reset()
    }
}

@Composable
private fun CodeStep(submit: (PairingCode, String) -> Unit, back: () -> Unit) {
    var code by remember { mutableStateOf("") }
    var address by remember { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    LaunchedEffect(Unit) { focus.requestFocus() }
    val parsed = PairingCode.parse(code)
    val addressValid = PairingOffer.validAddress(address.trim())
    Column(Modifier.fillMaxSize().background(Palette.canvas).statusBarsPadding().navigationBarsPadding().imePadding()) {
        Row(Modifier.padding(horizontal = 12.dp)) { GlassIconButton(Icons.Rounded.ChevronLeft, "Back", GlassTint.Panel, onClick = back) }
        Text("Enter the code", style = ui(26f, FontWeight.Bold), color = Palette.text, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 12.dp))
        Text(
            "The computer shows a 12-character code under its QR code.", style = ui(15f), color = Palette.muted,
            modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 6.dp),
        )
        Box(
            Modifier.padding(start = 16.dp, end = 16.dp, top = 24.dp).fillMaxWidth().height(64.dp)
                .background(Palette.panel, RoundedCornerShape(14.dp)),
            contentAlignment = Alignment.Center,
        ) {
            if (code.isEmpty()) Text("XXXX-XXXX-XXXX", style = uiMono(24f, FontWeight.Medium), color = Palette.faint)
            BasicTextField(
                code, { code = PairingCode.format(it) }, singleLine = true,
                textStyle = uiMono(24f, FontWeight.Medium).copy(color = Palette.text, textAlign = TextAlign.Center),
                cursorBrush = SolidColor(Palette.accent),
                keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Characters, autoCorrectEnabled = false, keyboardType = KeyboardType.Ascii),
                modifier = Modifier.fillMaxWidth().focusRequester(focus),
            )
        }
        GroupLabel("Computer address")
        Box(
            Modifier.padding(horizontal = 16.dp).fillMaxWidth().height(48.dp).background(Palette.panel, RoundedCornerShape(14.dp)).padding(horizontal = 14.dp),
            contentAlignment = Alignment.CenterStart,
        ) {
            if (address.isEmpty()) Text("100.96.31.50:28655", style = uiMono(16f), color = Palette.faint)
            BasicTextField(
                address, { address = it }, singleLine = true, textStyle = uiMono(16f).copy(color = Palette.text),
                cursorBrush = SolidColor(Palette.accent),
                keyboardOptions = KeyboardOptions(autoCorrectEnabled = false, keyboardType = KeyboardType.Uri),
                modifier = Modifier.fillMaxWidth(),
            )
        }
        Text(
            "Shown on the computer under Settings → Remote access → Listening on.", style = ui(12.5f), color = Palette.faint,
            modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp),
        )
        Spacer(Modifier.weight(1f))
        CapsuleButton(
            "Continue", { parsed?.let { submit(it, address.trim()) } }, Modifier.padding(start = 16.dp, end = 16.dp, bottom = 12.dp),
            kind = ButtonKind.Primary, height = 50.dp, expand = true, enabled = parsed != null && addressValid,
        )
    }
}

private sealed interface Phase {
    data object Waiting : Phase
    data class Paired(val name: String) : Phase
    data class Failed(val reason: String) : Phase
}

/** The handshake: Noise with the computer, then its person approves. */
@Composable
private fun PairingStep(target: PairStep, done: () -> Unit, retry: () -> Unit) {
    val app = LocalApp.current
    val haptics = rememberHaptics()
    var phase by remember(target) { mutableStateOf<Phase>(Phase.Waiting) }
    val title = when (target) {
        is PairStep.Offer -> target.offer.name
        is PairStep.Typed -> target.address
        else -> ""
    }
    val hostFingerprint = (target as? PairStep.Offer)?.let { runCatching { fingerprint(it.offer.hostKey) }.getOrNull() }
    LaunchedEffect(target) {
        val live = app.live
        if (live == null) {
            phase = Phase.Failed("Pairing isn’t available in the demo. Launch without the demo options.")
            return@LaunchedEffect
        }
        phase = try {
            val host = when (target) {
                is PairStep.Offer -> live.pair(target.uri)
                is PairStep.Typed -> live.pair(target.code.toString(), target.address)
                else -> return@LaunchedEffect
            }
            haptics.success()
            Phase.Paired(host.name)
        } catch (error: LinkException) {
            Phase.Failed(describe(error))
        } catch (error: kotlinx.coroutines.CancellationException) {
            throw error
        } catch (error: Exception) {
            Phase.Failed(error.message ?: error.toString())
        }
    }

    Column(
        horizontalAlignment = Alignment.CenterHorizontally,
        modifier = Modifier.fillMaxSize().background(Palette.canvas).statusBarsPadding().navigationBarsPadding().padding(horizontal = 16.dp),
    ) {
        Spacer(Modifier.weight(1f))
        Box(
            Modifier.size(96.dp).background(Palette.panel, RoundedCornerShape(28.dp)).border(1.dp, Palette.edge, RoundedCornerShape(28.dp)),
            contentAlignment = Alignment.Center,
        ) {
            when (phase) {
                Phase.Waiting -> {
                    Icon(Icons.Rounded.DesktopMac, null, tint = Palette.text, modifier = Modifier.size(40.dp))
                    CircularProgressIndicator(color = Palette.running, strokeWidth = 2.5.dp, modifier = Modifier.size(24.dp).offset(40.dp, 40.dp))
                }
                is Phase.Paired -> Icon(Icons.Rounded.Check, null, tint = Palette.success, modifier = Modifier.size(42.dp))
                is Phase.Failed -> Icon(Icons.Rounded.WarningAmber, null, tint = Palette.warning, modifier = Modifier.size(38.dp))
            }
        }
        val headline = when (val p = phase) {
            Phase.Waiting -> "Approve on $title"
            is Phase.Paired -> "Paired with ${p.name}"
            is Phase.Failed -> "Couldn’t pair"
        }
        val message = when (val p = phase) {
            Phase.Waiting -> if (target is PairStep.Typed) {
                "On the computer, check that both screens show the same key, then approve this phone."
            } else {
                "The computer is asking whether to let this phone control it. Approve it there."
            }
            is Phase.Paired -> "Its sessions show up in a moment. You can revoke this phone anytime from its Settings → Remote access."
            is Phase.Failed -> p.reason
        }
        Text(headline, style = ui(24f, FontWeight.Bold), color = Palette.text, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 22.dp, start = 24.dp, end = 24.dp))
        Text(message, style = ui(15f), color = Palette.muted, textAlign = TextAlign.Center, modifier = Modifier.padding(top = 8.dp, start = 30.dp, end = 30.dp))
        if (phase == Phase.Waiting && hostFingerprint != null) {
            Text(
                hostFingerprint, style = uiMono(20f, FontWeight.Medium), color = Palette.text,
                modifier = Modifier.padding(top = 20.dp).background(Palette.panel, RoundedCornerShape(14.dp)).padding(horizontal = 18.dp, vertical = 12.dp),
            )
            Text("The computer shows the same key under Remote access.", style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(top = 8.dp))
        }
        Spacer(Modifier.weight(1f))
        when (phase) {
            Phase.Waiting -> CapsuleButton("Cancel", done, Modifier.padding(bottom = 12.dp), kind = ButtonKind.Secondary, height = 50.dp, expand = true)
            is Phase.Paired -> CapsuleButton("Done", done, Modifier.padding(bottom = 12.dp), kind = ButtonKind.Primary, height = 50.dp, expand = true)
            is Phase.Failed -> CapsuleButton("Try again", retry, Modifier.padding(bottom = 12.dp), kind = ButtonKind.Primary, height = 50.dp, expand = true)
        }
    }
}
