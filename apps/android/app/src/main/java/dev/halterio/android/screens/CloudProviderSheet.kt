package dev.halterio.android.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.Dns
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.repeatOnLifecycle
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.PickerAccessory
import dev.halterio.android.design.PickerHeader
import dev.halterio.android.design.PickerLabel
import dev.halterio.android.design.PickerLeading
import dev.halterio.android.design.PickerPages
import dev.halterio.android.design.PickerRow
import dev.halterio.android.design.PickerScreen
import dev.halterio.android.design.PickerSymbol
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.link.ffi.AccountProviders
import dev.halterio.android.link.ffi.CloudConnection
import dev.halterio.android.link.ffi.CloudDisconnect
import dev.halterio.android.link.ffi.CloudMachinePlace
import dev.halterio.android.link.ffi.CloudProvider
import dev.halterio.android.link.ffi.CloudProviderSignIn
import dev.halterio.android.link.ffi.CloudProviderSignInStep
import dev.halterio.android.link.ffi.cloudSignInWaitingText
import dev.halterio.android.model.SafeLinks
import dev.halterio.android.model.cloudProviderSignInStep
import dev.halterio.android.model.cloudProviders
import dev.halterio.android.model.connectCloudProvider
import dev.halterio.android.model.disconnectCloudProvider
import dev.halterio.android.model.others
import dev.halterio.android.model.provider
import dev.halterio.android.model.refreshAccountCloud
import dev.halterio.android.model.setCloudMachinePlace
import dev.halterio.android.model.startCloudProviderSignIn
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

// The person's cloud provider accounts (docs/design/cloud-providers.md §1):
// the card on the Computers tab, and the sheet it opens, also from the
// Account screen and New session. No price and no billing page is shown here,
// as on iOS. Port of the iOS `Screens/Computers/CloudProviderSheet.swift`.

/** A page of the cloud provider sheet. */
sealed interface ProviderRoute {
    /** [CloudProvider.id]. */
    data class Connect(val provider: String) : ProviderRoute

    /** "Your own server". */
    data object Server : ProviderRoute
}

/** Said while nothing is connected. */
private const val INTRO =
    "Cloud runs your sessions and your agents’ builds on machines in your own account at a cloud provider, so they keep going when your computers are off."

private const val INSTALL_COMMAND = "curl -fsSL https://halterio.com/install.sh | sh"

private val plate = RoundedCornerShape(14.dp)

/** Top of the Cloud section: Connect a cloud provider, or each account connected with how it stands. */
@Composable
fun CloudProviderCard(providers: AccountProviders) {
    val app = LocalApp.current
    var open by remember { mutableStateOf<List<ProviderRoute>?>(null) }
    LaunchedEffect(app.demoProviderSheet) {
        // Captures open the sheet at a page.
        app.demoProviderSheet?.let {
            app.demoProviderSheet = null
            open = it
        }
    }

    val card = Modifier.fillMaxWidth().clip(RoundedCornerShape(Metrics.cardRadius)).background(Palette.panel)
    if (providers.connections.isEmpty()) {
        Column(card.padding(14.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
            Text(INTRO, style = ui(14f), color = Palette.muted)
            CapsuleButton("Connect a cloud provider", { open = emptyList() }, kind = ButtonKind.Primary, height = 44.dp, expand = true)
        }
    } else {
        Column(card) {
            providers.connections.forEachIndexed { index, connection ->
                if (index > 0) Box(Modifier.padding(start = 14.dp).fillMaxWidth().height(1.dp).background(Palette.hairline))
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    modifier = Modifier.fillMaxWidth()
                        .clickable(role = Role.Button, onClickLabel = "Opens your cloud provider accounts") { open = emptyList() }
                        .padding(14.dp),
                ) {
                    Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        ConnectionTitle(connection)
                        Text(
                            connection.note ?: connection.detail, style = ui(12.5f),
                            color = if (connection.note == null) Palette.muted else Palette.warning,
                        )
                    }
                    if (connection.needsReconnect) {
                        CapsuleButton(
                            "Reconnect", { open = listOf(ProviderRoute.Connect(connection.provider)) },
                            Modifier.semantics { contentDescription = "Reconnect ${connection.name}" }, kind = ButtonKind.Primary,
                        )
                    } else {
                        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
                    }
                }
            }
        }
    }

    open?.let { CloudProviderSheet(it) { open = null } }
}

/** "Boat", and how the account at it stands. */
@Composable
private fun ConnectionTitle(connection: CloudConnection) {
    val tone = when {
        connection.needsReconnect -> Palette.danger
        connection.note != null -> Palette.warning
        else -> Palette.success
    }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Text(
            connection.name, style = ui(16f, FontWeight.SemiBold), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis,
            modifier = Modifier.weight(1f, fill = false),
        )
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
            StateMark(tone)
            Text(connection.state, style = ui(12.5f), color = tone, maxLines = 1)
        }
    }
}

/** The cloud provider sheet, opened at the last of `start`'s pages. */
@Composable
fun CloudProviderSheet(start: List<ProviderRoute> = emptyList(), onDismiss: () -> Unit) {
    PickerScreen(onDismiss) { close ->
        var pages by remember(start) { mutableStateOf(start) }
        PickerPages(
            pages, { pages = it },
            root = { ProviderList { pages = pages + it } },
            page = { route ->
                when (route) {
                    is ProviderRoute.Connect -> ConnectProviderPage(route.provider) { pages = emptyList() }
                    ProviderRoute.Server -> OwnServerPage(close)
                }
            },
        )
    }
}

@Composable
private fun Page(title: String, leading: PickerLeading, side: Int = 20, content: @Composable ColumnScope.() -> Unit) {
    Column(Modifier.fillMaxSize()) {
        PickerHeader(title, leading = leading)
        Column(
            Modifier.weight(1f).fillMaxWidth().verticalScroll(rememberScrollState()).padding(start = side.dp, end = side.dp, top = 8.dp, bottom = 24.dp),
            content = content,
        )
    }
}

/** The accounts connected, where new machines go when there is a choice, and what else can be connected. */
@Composable
private fun ProviderList(push: (ProviderRoute) -> Unit) {
    val workspace = LocalApp.current.workspace
    LaunchedEffect(Unit) { workspace.refreshAccountCloud() }
    Page("Cloud provider", PickerLeading.Close, side = 12) {
        val providers = workspace.cloudProviders ?: return@Page
        val none = providers.connections.isEmpty()
        if (none) {
            Text(INTRO, style = ui(14.5f), color = Palette.muted, modifier = Modifier.padding(start = 10.dp, end = 10.dp, top = 8.dp, bottom = 12.dp))
        }
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            for (connection in providers.connections) ConnectionCard(connection) { push(ProviderRoute.Connect(connection.provider)) }
        }
        for (place in providers.places) MachinePlace(place)
        if (!none && providers.others.isNotEmpty()) PickerLabel("Connect another")
        for (provider in providers.others) {
            ProviderRow(Icons.Rounded.Cloud, provider.name, provider.about, provider.uses) { push(ProviderRoute.Connect(provider.id)) }
        }
        if (none) PickerLabel("Without a cloud provider")
        ProviderRow(
            Icons.Rounded.Dns, "Your own server", "Any Linux machine works as a computer: install Halterio on it, then pair it.",
        ) { push(ProviderRoute.Server) }
    }
}

@Composable
private fun ProviderRow(icon: ImageVector, title: String, detail: String, note: String? = null, onClick: () -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp).clip(RoundedCornerShape(12.dp))
            .clickable(role = Role.Button, onClick = onClick).padding(horizontal = 10.dp, vertical = 10.dp),
    ) {
        PickerSymbol(icon)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = ui(15.5f, FontWeight.Medium), color = Palette.text)
            Text(detail, style = ui(12.5f), color = Palette.muted)
            note?.let { Text(it, style = ui(12.5f), color = Palette.faint) }
        }
        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
    }
}

/** One connected account: what is in it, what is wrong with it, Reconnect and Disconnect. */
@Composable
private fun ConnectionCard(connection: CloudConnection, reconnect: () -> Unit) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    var asking by remember { mutableStateOf(false) }
    /** The edge's own count, when machines turned up since the list was read. */
    var left by remember { mutableStateOf<String?>(null) }
    var working by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val forget = left != null || connection.hasMachines

    fun disconnect() {
        asking = false
        working = true
        error = null
        scope.launch {
            try {
                val outcome = workspace.disconnectCloudProvider(connection, forget)
                if (outcome is CloudDisconnect.MachinesLeft) {
                    left = outcome.text
                    asking = true
                }
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                error = failure.message ?: "Couldn’t disconnect ${connection.name}. Try again."
            } finally {
                working = false
            }
        }
    }

    Column(Modifier.fillMaxWidth().background(Palette.canvas, plate).padding(14.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        ConnectionTitle(connection)
        Text(connection.detail, style = ui(13f), color = Palette.muted)
        connection.note?.let { Text(it, style = ui(13f), color = Palette.warning) }
        error?.let { Text(it, style = ui(13f), color = Palette.danger) }
        Row(Modifier.padding(top = 4.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            if (connection.needsReconnect) {
                CapsuleButton(
                    "Reconnect", reconnect, Modifier.semantics { contentDescription = "Reconnect ${connection.name}" }, kind = ButtonKind.Primary,
                )
            }
            CapsuleButton(
                if (working) "Disconnecting…" else "Disconnect", { asking = true },
                Modifier.semantics { contentDescription = "Disconnect ${connection.name}" }, enabled = !working,
            )
        }
    }

    if (asking) {
        AlertDialog(
            onDismissRequest = { asking = false },
            title = { Text("Disconnect ${connection.name}?", style = ui(18f, FontWeight.SemiBold)) },
            text = { Text(left ?: connection.disconnectText, style = ui(14f)) },
            confirmButton = {
                TextButton(::disconnect) {
                    Text(if (forget) "Disconnect and leave them" else "Disconnect", color = Palette.danger, style = ui(15f, FontWeight.SemiBold))
                }
            },
            dismissButton = { TextButton({ asking = false }) { Text("Cancel", color = Palette.text, style = ui(15f)) } },
            containerColor = Palette.panel,
            titleContentColor = Palette.text,
            textContentColor = Palette.muted,
        )
    }
}

/** "New Cloud computers": which connected account they are made in. */
@Composable
private fun MachinePlace(place: CloudMachinePlace) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    var saving by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    PickerLabel(place.title)
    for (choice in place.choices) {
        PickerRow(
            choice.name,
            {
                if (choice.id != place.connectionId) {
                    saving = true
                    scope.launch {
                        try {
                            error = workspace.setCloudMachinePlace(place.what, choice.id)
                        } finally {
                            saving = false
                        }
                    }
                }
            },
            selected = choice.id == place.connectionId, accessory = PickerAccessory.Check, enabled = !saving,
        ) { PickerSymbol(Icons.Rounded.Cloud) }
    }
    error?.let { Text(it, style = ui(12.5f), color = Palette.danger, modifier = Modifier.padding(start = 10.dp, end = 10.dp, top = 4.dp)) }
}

/**
 * Connect one provider: sign in on its page in the browser, or paste an API
 * key. The key goes to Halterio once and is not kept on the phone.
 */
@Composable
private fun ConnectProviderPage(id: String, done: () -> Unit) {
    val workspace = LocalApp.current.workspace
    val browser = LocalUriHandler.current
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    val scope = rememberCoroutineScope()
    // Not saved with the activity's state: that would write the key to disk.
    var key by remember { mutableStateOf("") }
    var working by remember { mutableStateOf(false) }
    var signIn by remember { mutableStateOf<CloudProviderSignIn?>(null) }
    var error by remember { mutableStateOf<String?>(null) }

    // mobile-link only passes the provider's page on.
    fun open(url: String) = runCatching { browser.openUri(url) }

    fun connect() {
        val sent = key.trim()
        if (sent.isEmpty() || working) return
        working = true
        error = null
        scope.launch {
            try {
                error = workspace.connectCloudProvider(id, sent)
                key = ""
                if (error == null) done()
            } finally {
                working = false
            }
        }
    }

    fun startSignIn() {
        if (working) return
        // The other way in: a key typed before isn't used.
        key = ""
        working = true
        error = null
        scope.launch {
            try {
                val started = workspace.startCloudProviderSignIn(id)
                signIn = started
                open(started.url)
            } catch (cancelled: CancellationException) {
                throw cancelled
            } catch (failure: Exception) {
                error = failure.message ?: "Couldn’t open the sign-in page. Try again."
            } finally {
                working = false
            }
        }
    }

    // Asked about while the app is in front: again each time the person comes back from the page.
    LaunchedEffect(signIn?.flowId) {
        val flow = signIn ?: return@LaunchedEffect
        lifecycle.repeatOnLifecycle(Lifecycle.State.RESUMED) {
            while (signIn != null) {
                when (val step = workspace.cloudProviderSignInStep(flow)) {
                    CloudProviderSignInStep.Waiting -> delay(flow.intervalSecs.toLong() * 1_000)
                    CloudProviderSignInStep.Connected -> {
                        signIn = null
                        done()
                    }
                    is CloudProviderSignInStep.Failed -> {
                        error = step.message
                        signIn = null
                    }
                }
            }
        }
    }

    val providers = workspace.cloudProviders
    val provider = providers?.provider(id)
    val verb = if (providers?.connections?.any { it.provider == id } == true) "Reconnect" else "Connect"
    Page("$verb ${provider?.name.orEmpty()}", PickerLeading.Back) {
        if (provider == null) return@Page
        Text(provider.before, style = ui(14.5f), color = Palette.muted, modifier = Modifier.padding(top = 8.dp))
        val started = signIn
        if (started != null) {
            Row(
                verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp),
                modifier = Modifier.padding(top = 24.dp),
            ) {
                CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
                Text(cloudSignInWaitingText(provider.name), style = ui(15f), color = Palette.text)
            }
            CapsuleButton("Open the page again", { open(started.url) }, Modifier.padding(top = 18.dp), height = 46.dp, expand = true)
            CapsuleButton("Cancel", { signIn = null }, Modifier.padding(top = 4.dp), kind = ButtonKind.Ghost, height = 46.dp, expand = true)
        } else {
            if (provider.bySignIn) {
                CapsuleButton(
                    "Sign in to ${provider.name}", ::startSignIn, Modifier.padding(top = 20.dp),
                    kind = ButtonKind.Primary, height = 46.dp, expand = true, enabled = !working,
                )
            }
            if (provider.byKey) KeyWay(provider, key, { key = it }, working, ::connect) { open(it) }
        }
        error?.let { Text(it, style = ui(13.5f), color = Palette.danger, modifier = Modifier.padding(top = 14.dp)) }
    }
}

@Composable
private fun KeyWay(provider: CloudProvider, key: String, onKey: (String) -> Unit, working: Boolean, connect: () -> Unit, open: (String) -> Unit) {
    val clipboard = LocalClipboardManager.current
    // Without a key it is the sign-in that is working.
    val connecting = working && key.isNotBlank()
    Text(
        if (provider.bySignIn) "or use an API key" else "API key", style = ui(13f, FontWeight.Medium), color = Palette.muted,
        textAlign = if (provider.bySignIn) TextAlign.Center else TextAlign.Start, modifier = Modifier.fillMaxWidth().padding(top = 20.dp),
    )
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.padding(top = 10.dp).fillMaxWidth().heightIn(min = 50.dp).background(Palette.canvas, plate).padding(start = 14.dp, end = 6.dp),
    ) {
        Box(Modifier.weight(1f), contentAlignment = Alignment.CenterStart) {
            if (key.isEmpty()) Text(provider.keyPlaceholder ?: "API key", style = uiMono(15f), color = Palette.faint, maxLines = 1)
            BasicTextField(
                key, onKey, enabled = !working, singleLine = true, textStyle = uiMono(15f).copy(color = Palette.text),
                cursorBrush = SolidColor(Palette.accent), visualTransformation = PasswordVisualTransformation(),
                keyboardOptions = KeyboardOptions(
                    capitalization = KeyboardCapitalization.None, autoCorrectEnabled = false,
                    keyboardType = KeyboardType.Password, imeAction = ImeAction.Done,
                ),
                keyboardActions = KeyboardActions(onDone = { connect() }),
                modifier = Modifier.fillMaxWidth().semantics { contentDescription = "API key" },
            )
        }
        CapsuleButton(
            "Paste", { clipboard.getText()?.text?.trim()?.takeIf { it.isNotEmpty() }?.let(onKey) }, kind = ButtonKind.Ghost, enabled = !working,
        )
    }
    provider.keyHint?.let { Text(it, style = ui(13f), color = Palette.faint, modifier = Modifier.padding(top = 8.dp)) }
    CapsuleButton(
        if (connecting) "Connecting…" else "Connect", connect, Modifier.padding(top = 12.dp),
        kind = if (provider.bySignIn) ButtonKind.Secondary else ButtonKind.Primary, height = 46.dp, expand = true,
        enabled = !working && key.isNotBlank(), busy = connecting,
    )
    SafeLinks.https(provider.keyUrl)?.let { url ->
        CapsuleButton("Make a key at ${provider.name}", { open(url) }, Modifier.padding(top = 4.dp), kind = ButtonKind.Ghost, height = 46.dp, expand = true)
    }
}

/** "Your own server": any Linux machine is a computer once Halterio is on it, paired like the others. */
@Composable
private fun OwnServerPage(close: () -> Unit) {
    val app = LocalApp.current
    val clipboard = LocalClipboardManager.current
    var copied by remember { mutableStateOf(false) }
    Page("Your own server", PickerLeading.Back) {
        Text(
            "Any Linux machine works as a computer, and needs no cloud provider. Install Halterio on it, then pair it with this phone.",
            style = ui(14.5f), color = Palette.muted, modifier = Modifier.padding(top = 8.dp),
        )
        Column(
            Modifier.padding(top = 18.dp).fillMaxWidth().background(Palette.canvas, plate).padding(14.dp),
            verticalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            SelectionContainer { Text(INSTALL_COMMAND, style = uiMono(13f), color = Palette.text) }
            CapsuleButton(if (copied) "Copied" else "Copy the command", {
                clipboard.setText(AnnotatedString(INSTALL_COMMAND))
                copied = true
            })
        }
        CapsuleButton("Pair a computer", {
            close()
            app.newThread = null
            app.pairing = AppModel.PairingRequest()
        }, Modifier.padding(top = 18.dp), kind = ButtonKind.Primary, height = 46.dp, expand = true)
    }
}
