package dev.halterio.android.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ProviderMark
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.SafeLinks
import dev.halterio.android.model.AgentAccountRow
import dev.halterio.android.model.AgentLogin
import dev.halterio.android.model.Harness
import dev.halterio.android.model.Host
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

/** The agents a Cloud computer runs with a sign-in of their own. */
private val signInAgents = listOf(Harness.ClaudeCode, Harness.Codex)

/**
 * A computer's agents and who each is signed in as, with Sign in for the ones
 * that aren't: how a new Cloud computer gets its Claude or ChatGPT sign-in
 * from the phone (docs/design/mobile-app.md §4.10). The sign-in happens on
 * the computer; only the one-time code passes through the phone. Port of the
 * iOS `AgentsGroup`.
 */
@Composable
fun AgentsGroup(host: Host) {
    val workspace = LocalApp.current.workspace
    val online = host.link.isOnline
    var accounts by remember(host.id) { mutableStateOf<List<AgentAccountRow>?>(null) }
    var signingIn by remember { mutableStateOf<Harness?>(null) }
    var reloads by remember { mutableIntStateOf(0) }

    LaunchedEffect(host.id, online, reloads) {
        accounts = if (!online) {
            null
        } else {
            try {
                workspace.agentAccounts(host.id)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                emptyList()
            }
        }
    }

    GroupLabel("Agents")
    SettingsGroup(
        rows = signInAgents.map { harness ->
            @Composable {
                val listed = accounts
                val account = listed?.firstOrNull { it.harness == harness && it.active } ?: listed?.firstOrNull { it.harness == harness }
                val line = when {
                    !online -> ""
                    listed == null -> "Checking…"
                    account == null -> "Not signed in"
                    else -> account.label.ifEmpty { "Signed in" }
                }
                SettingsRow {
                    Box(Modifier.width(22.dp), contentAlignment = Alignment.Center) { ProviderMark(harness, 16.dp) }
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                        Text(harness.displayName, style = ui(15f, FontWeight.Medium), color = Palette.text)
                        if (line.isNotEmpty()) {
                            Text(
                                line, style = ui(12.5f), color = if (account == null) Palette.faint else Palette.success,
                                maxLines = 1, overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                    if (online && listed != null) {
                        CapsuleButton(
                            if (account == null) "Sign in" else "Change", { signingIn = harness },
                            Modifier.semantics {
                                contentDescription =
                                    if (account == null) "Sign in to ${harness.displayName}" else "Change the ${harness.displayName} sign-in"
                            },
                            kind = if (account == null) ButtonKind.Primary else ButtonKind.Secondary,
                        )
                    }
                }
            }
        },
    )
    Text(
        if (online) "Each agent signs in on this computer itself, and its sign-in stays there." else "Start ${host.name} to see and change its sign-ins.",
        style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp),
    )

    signingIn?.let { harness ->
        AgentSignInSheet(host, harness) {
            signingIn = null
            reloads++
        }
    }
}

/**
 * One agent's sign-in on a computer: open its page in the browser, then paste
 * the code the page shows (Claude Code), or type the code shown here into the
 * page (Codex).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AgentSignInSheet(host: Host, harness: Harness, onDismiss: () -> Unit) {
    val workspace = LocalApp.current.workspace
    val uriHandler = LocalUriHandler.current
    val clipboard = LocalClipboardManager.current
    val scope = rememberCoroutineScope()
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var login by remember { mutableStateOf<AgentLogin?>(null) }
    var code by remember { mutableStateOf("") }
    var error by remember { mutableStateOf<String?>(null) }
    var working by remember { mutableStateOf(false) }
    var finished by remember { mutableStateOf(false) }
    var attempts by remember { mutableIntStateOf(0) }

    LaunchedEffect(attempts) {
        error = null
        try {
            login = workspace.startAgentLogin(host.id, harness)
        } catch (cancelled: CancellationException) {
            throw cancelled
        } catch (failure: Exception) {
            error = "Couldn’t start the sign-in on ${host.name}. ${failure.message.orEmpty()}".trim()
        }
    }
    // A device-code sign-in finishes on the page: ask the computer until it
    // did, for as long as the sheet is up.
    LaunchedEffect(login?.id) {
        val started = login?.takeIf { !it.takesPastedCode } ?: return@LaunchedEffect
        while (true) {
            delay(1_500)
            try {
                if (workspace.agentLoginFinished(host.id, started.id)) {
                    finished = true
                    onDismiss()
                    return@LaunchedEffect
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                error = "Couldn’t check the sign-in on ${host.name}. ${failure.message.orEmpty()}".trim()
                return@LaunchedEffect
            }
        }
    }
    // Closed before it finished: don't leave the sign-in waiting.
    val leftOpen = rememberUpdatedState(login?.takeIf { !finished })
    DisposableEffect(Unit) {
        onDispose {
            leftOpen.value?.let { open ->
                CoroutineScope(Dispatchers.Main.immediate).launch { workspace.cancelAgentLogin(host.id, open.id) }
            }
        }
    }

    fun finish() {
        val started = login ?: return
        val pasted = code.trim()
        if (working || pasted.isEmpty()) return
        working = true
        error = null
        scope.launch {
            try {
                workspace.completeAgentLogin(host.id, started.id, pasted)
                finished = true
                onDismiss()
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                error = "That code didn’t work. Copy it again from the page."
            } finally {
                working = false
            }
        }
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = state,
        containerColor = Palette.canvas,
        shape = RoundedCornerShape(topStart = Metrics.sheetRadius, topEnd = Metrics.sheetRadius),
    ) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().imePadding().padding(start = 20.dp, end = 20.dp, top = 8.dp, bottom = 28.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
                ProviderMark(harness, 20.dp)
                Text("Sign in to ${harness.displayName}", style = ui(20f, FontWeight.Bold), color = Palette.text)
            }
            Text("on ${host.name}", style = ui(14.5f), color = Palette.muted, modifier = Modifier.padding(top = 4.dp))

            val started = login
            if (started != null) {
                Step(
                    1,
                    if (started.takesPastedCode) "Open the sign-in page and approve. It shows a code." else "Open the sign-in page and enter this code.",
                )
                started.userCode?.let { userCode ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        modifier = Modifier.padding(top = 10.dp).fillMaxWidth().heightIn(min = 56.dp)
                            .background(Palette.panel, RoundedCornerShape(14.dp)).padding(start = 14.dp, end = 8.dp),
                    ) {
                        Box(Modifier.weight(1f)) {
                            SelectionContainer { Text(userCode, style = uiMono(22f, FontWeight.Medium), color = Palette.text) }
                        }
                        CapsuleButton("Copy", { clipboard.setText(AnnotatedString(userCode)) }, kind = ButtonKind.Secondary)
                    }
                }
                CapsuleButton(
                    "Open the sign-in page", { SafeLinks.https(started.url)?.let { runCatching { uriHandler.openUri(it) } } }, Modifier.padding(top = 12.dp),
                    kind = if (started.takesPastedCode && code.isNotEmpty()) ButtonKind.Secondary else ButtonKind.Primary,
                    height = 46.dp, expand = true,
                )

                if (started.takesPastedCode) {
                    Step(2, "Paste the code here.")
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.padding(top = 10.dp).fillMaxWidth().heightIn(min = 50.dp)
                            .background(Palette.panel, RoundedCornerShape(14.dp)).padding(start = 14.dp, end = 6.dp),
                    ) {
                        Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
                            if (code.isEmpty()) Text("Code", style = uiMono(15f), color = Palette.faint)
                            BasicTextField(
                                code, { code = it }, singleLine = true, textStyle = uiMono(15f).copy(color = Palette.text),
                                cursorBrush = SolidColor(Palette.accent),
                                keyboardOptions = KeyboardOptions(
                                    capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false,
                                    keyboardType = KeyboardType.Ascii, imeAction = ImeAction.Done,
                                ),
                                keyboardActions = KeyboardActions(onDone = { finish() }),
                                modifier = Modifier.fillMaxWidth(),
                            )
                        }
                        CapsuleButton("Paste", { clipboard.getText()?.text?.trim()?.takeIf { it.isNotEmpty() }?.let { code = it } }, kind = ButtonKind.Ghost)
                    }
                    CapsuleButton(
                        "Finish sign-in", ::finish, Modifier.padding(top = 12.dp),
                        kind = ButtonKind.Primary, height = 46.dp, expand = true, enabled = !working && code.isNotBlank(),
                    )
                } else {
                    Waiting("Waiting for you to finish on the page…", Modifier.padding(top = 18.dp), 13.5f)
                }
            } else if (error == null) {
                Waiting("Starting the sign-in on ${host.name}…", Modifier.padding(top = 24.dp), 14f)
            }
            error?.let {
                Text(it, style = ui(13f), color = Palette.danger, modifier = Modifier.padding(top = 14.dp))
                if (started == null) {
                    CapsuleButton("Try again", { attempts++ }, Modifier.padding(top = 10.dp), kind = ButtonKind.Secondary, height = 42.dp)
                }
            }
        }
    }
}

@Composable
private fun Step(number: Int, text: String) {
    Row(
        verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.padding(top = 22.dp),
    ) {
        Box(Modifier.size(22.dp).background(Color.White.copy(alpha = 0.08f), CircleShape), contentAlignment = Alignment.Center) {
            Text("$number", style = ui(12.5f, FontWeight.Bold), color = Palette.muted)
        }
        Text(text, style = ui(14.5f), color = Palette.text)
    }
}

@Composable
private fun Waiting(text: String, modifier: Modifier, size: Float) {
    Row(modifier, verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
        Text(text, style = ui(size), color = Palette.muted)
    }
}
