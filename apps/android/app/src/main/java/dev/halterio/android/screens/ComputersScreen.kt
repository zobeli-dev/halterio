package dev.halterio.android.screens

import dev.halterio.android.link.ffi.cloudComputerIdleText
import dev.halterio.android.model.cloudSandboxPicture
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Check
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.QrCodeScanner
import androidx.compose.material.icons.rounded.Remove
import androidx.compose.material.icons.rounded.Terminal
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.AlignmentLine
import androidx.compose.ui.layout.FirstBaseline
import androidx.compose.ui.layout.LastBaseline
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ProjectChip
import dev.halterio.android.design.ScreenHeader
import dev.halterio.android.design.ScreenTitle
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.CloudAction
import dev.halterio.android.model.cloudUse
import dev.halterio.android.model.signedIn
import dev.halterio.android.model.CloudComputer
import dev.halterio.android.model.Formatting
import dev.halterio.android.model.Host
import dev.halterio.android.model.LinkState
import dev.halterio.android.model.Scope
import dev.halterio.android.model.ScopeSource
import dev.halterio.android.model.accountCloudComputer
import dev.halterio.android.model.accountComputer
import dev.halterio.android.model.listedHosts
import kotlinx.coroutines.launch

@Composable
fun ComputersScreen() {
    val app = LocalApp.current
    val workspace = app.workspace
    TabRootScroll(heroHeight = 420.dp) {
        Spacer(Modifier.height(Metrics.minTarget))
        ScreenTitle("Computers")
        Column(verticalArrangement = Arrangement.spacedBy(DISTRO_GAP), modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 4.dp)) {
            // A Cloud computer the phone reaches itself is in the Cloud section below.
            for (host in workspace.listedHosts) {
                HostCard(host) { app.select(AppModel.Route.Computer(host.id)) }
                // Its WSL distros, reached through it (W7c): read-only, they're the Windows computer's to rename or remove.
                for (distro in host.distros) DistroRow(distro, host)
            }
            Box(Modifier.padding(bottom = if (workspace.accountCloud == null) 0.dp else 8.dp)) { CloudComputersSection() }
            // Sandboxes no listed session owns: they may still run.
            if (workspace.signedIn) {
                Box(Modifier.padding(bottom = 8.dp)) { OtherSandboxesSection(workspace.cloudSandboxPicture().others) }
            }
            DashedButton("Pair a computer", Icons.Rounded.QrCodeScanner) { app.pairing = AppModel.PairingRequest() }
            SignInButton(dashed = true)
        }
        if (workspace.isDemo) {
            Text(
                "Demo computers. Launch without the demo options to use your own.",
                style = ui(13f), color = Palette.faint, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 18.dp),
            )
        }
    }
}

/** How far a distro's row is set in under its computer, and the gap between cards in the list, which its branch line crosses. */
private val DISTRO_INDENT = 28.dp
private val DISTRO_GAP = 10.dp

/** A WSL distro under the Windows computer that relays it (W7c): its name and the computer it's reached through. Nothing to open or manage here. */
@Composable
private fun DistroRow(distro: dev.halterio.android.model.RelayedComputer, host: Host) {
    val online = host.link.isOnline
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier
            // The indent alone read as a card out of line; the branch says whose it is.
            .drawBehind {
                val x = 13.dp.toPx()
                val turn = 7.dp.toPx()
                val middle = size.height / 2
                val branch = Path().apply {
                    // From the computer's card, across the gap between cards, into this row.
                    moveTo(x, -DISTRO_GAP.toPx() + 2.dp.toPx())
                    lineTo(x, middle - turn)
                    quadraticTo(x, middle, x + turn, middle)
                    lineTo(DISTRO_INDENT.toPx() - 5.dp.toPx(), middle)
                }
                drawPath(branch, Palette.edge, style = Stroke(1.5.dp.toPx(), cap = StrokeCap.Round))
            }
            .padding(start = DISTRO_INDENT).fillMaxWidth()
            .background(Palette.panel.copy(alpha = 0.6f), RoundedCornerShape(Metrics.cardRadius))
            .padding(horizontal = 14.dp, vertical = 10.dp),
    ) {
        Box(Modifier.size(32.dp).background(Color.White.copy(alpha = 0.07f), RoundedCornerShape(10.dp)), contentAlignment = Alignment.Center) {
            Icon(Icons.Rounded.Terminal, null, tint = if (online) Palette.text else Palette.muted, modifier = Modifier.size(18.dp))
        }
        Column(Modifier.weight(1f)) {
            Text(distro.name, style = ui(15f, FontWeight.Medium), color = if (online) Palette.text else Palette.muted, maxLines = 1)
            Text(if (online) "Through ${host.name}" else "Through ${host.name} · offline", style = ui(12.5f), color = Palette.muted, maxLines = 1)
        }
    }
}

/** A computer: its name and whether it's online. Access and projects live on its detail page. */
@Composable
private fun HostCard(host: Host, onClick: () -> Unit) {
    val app = LocalApp.current
    val online = host.link.isOnline
    val shape = RoundedCornerShape(Metrics.cardRadius)
    // Split view: the computer open beside the list.
    val open = app.isSplit && (app.path(AppModel.Tab.Computers).firstOrNull() as? AppModel.Route.Computer)?.id == host.id
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier.fillMaxWidth()
            .then(if (online) Modifier.matteGlass(GlassTint.Panel, shape) else Modifier.background(Palette.panel, shape))
            .then(if (open) Modifier.background(Palette.selected, shape) else Modifier)
            .clip(shape).clickable(onClick = onClick).padding(14.dp),
    ) {
        Box(Modifier.size(42.dp).background(Color.White.copy(alpha = 0.07f), RoundedCornerShape(12.dp)), contentAlignment = Alignment.Center) {
            Icon(host.kindIcon, null, tint = if (online) Palette.text else Palette.muted, modifier = Modifier.size(22.dp))
        }
        Column(Modifier.weight(1f)) {
            Text(host.name, style = ui(16f, FontWeight.SemiBold), color = if (online) Palette.text else Palette.muted, maxLines = 1)
            LinkStateLine(host)
        }
        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
    }
}

/**
 * How the phone reaches a computer, on one line: when the round trip doesn't
 * fit (a card in a tablet's sidebar), it is left out instead of wrapping to a
 * second line by itself.
 */
@Composable
fun LinkStateLine(host: Host) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
        val style = ui(12.5f)
        @Composable
        fun line(text: AnnotatedString) = Text(text, style = style, color = Palette.muted, maxLines = 1, softWrap = false, overflow = TextOverflow.Ellipsis)
        when (val link = host.link) {
            is LinkState.Connected -> {
                StateMark(Palette.success)
                fun connected(latency: String?) = buildAnnotatedString {
                    withStyle(SpanStyle(color = Palette.success)) { append("Connected") }
                    append(" · ${link.path.label}")
                    if (latency != null) append(" · $latency")
                }
                FirstThatFits {
                    line(connected(Formatting.latency(link.rttMilliseconds)))
                    line(connected(null))
                }
            }
            LinkState.Connecting -> {
                StateMark(null)
                line(AnnotatedString("Connecting…"))
            }
            is LinkState.Offline -> {
                StateMark(Palette.faint)
                FirstThatFits {
                    line(AnnotatedString("Offline · ${Formatting.lastSeen(link.lastSeen)} · ${host.platform}"))
                    line(AnnotatedString("Offline · ${Formatting.lastSeen(link.lastSeen)}"))
                }
            }
        }
    }
}

/**
 * What a status line starts with: a dot, or a spinner while something is on
 * its way (`color` null). Both take the same box, so the words beside them
 * start at the same place and sit on the same line.
 */
@Composable
fun StateMark(color: Color?) {
    Box(Modifier.size(10.dp), contentAlignment = Alignment.Center) {
        if (color != null) {
            Box(Modifier.size(6.dp).background(color, CircleShape))
        } else {
            CircularProgressIndicator(color = Palette.muted, strokeWidth = 1.5.dp, modifier = Modifier.size(9.dp))
        }
    }
}

/**
 * Shows the first of [content]'s children that fits the width on one line
 * (the last when none does): a status line drops its least important fact
 * rather than wrap or cut it.
 */
@Composable
fun FirstThatFits(modifier: Modifier = Modifier, content: @Composable () -> Unit) {
    Layout(content, modifier) { measurables, constraints ->
        val pick = measurables.firstOrNull { it.maxIntrinsicWidth(constraints.maxHeight) <= constraints.maxWidth } ?: measurables.last()
        val placeable = pick.measure(constraints.copy(minWidth = 0, minHeight = 0))
        // The line keeps its baseline, for a row that aligns by it.
        val baselines = listOf<AlignmentLine>(FirstBaseline, LastBaseline).associateWith { placeable[it] }.filterValues { it != AlignmentLine.Unspecified }
        layout(placeable.width, placeable.height, alignmentLines = baselines) { placeable.place(0, 0) }
    }
}

@Composable
fun ComputerDetailScreen(hostId: String) {
    val app = LocalApp.current
    val workspace = app.workspace
    val host = workspace.host(hostId)
    var confirmForget by remember { mutableStateOf(false) }
    var addingProject by remember { mutableStateOf(false) }
    val scroll = rememberScrollState()
    var titleHeight by remember(hostId) { mutableIntStateOf(0) }
    val showName by remember(hostId, scroll) {
        derivedStateOf { titleHeight > 0 && scroll.value >= titleHeight }
    }
    Column(Modifier.fillMaxSize().background(Palette.canvas)) {
        ScreenHeader(if (showName && host != null) host.name else "Computer details", onBack = { app.pop() }, centered = true)
        if (host == null) return@Column
        Column(Modifier.fillMaxSize().verticalScroll(scroll).navigationBarsPadding()) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                modifier = Modifier.onSizeChanged { titleHeight = it.height }.padding(start = 20.dp, end = 20.dp, top = 8.dp),
            ) {
                Box(Modifier.size(56.dp).background(Palette.panel, RoundedCornerShape(16.dp)), contentAlignment = Alignment.Center) {
                    Icon(host.kindIcon, null, tint = Palette.text, modifier = Modifier.size(28.dp))
                }
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text(host.name, style = ui(24f, FontWeight.Bold), color = Palette.text)
                    LinkStateLine(host)
                    val error = workspace.hostErrors[host.id]
                    if (!host.link.isOnline && error != null) Text(error, style = ui(12.5f), color = Palette.muted)
                }
            }

            GroupLabel("Projects")
            SettingsGroup(
                rows = host.projects.map { project ->
                    @Composable {
                        SettingsRow(onClick = { app.newThread = AppModel.NewThreadRequest(host.id, project.id) }, enabled = host.link.isOnline) {
                            ProjectChip(project)
                            Text(project.name, style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                            Icon(Icons.Rounded.Add, "New session", tint = Palette.muted, modifier = Modifier.size(18.dp))
                        }
                    }
                } + {
                    SettingsRow(onClick = { addingProject = true }) {
                        Box(Modifier.size(20.dp).background(Color.White.copy(alpha = 0.08f), RoundedCornerShape(5.dp)), contentAlignment = Alignment.Center) {
                            Icon(Icons.Rounded.Add, null, tint = Palette.muted, modifier = Modifier.size(14.dp))
                        }
                        Text("Add project", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
                    }
                },
            )
            // It joins the list above, a tap from a session in it.
            if (addingProject) AddProjectSheet(host.id, onDismiss = { addingProject = false })

            // Signed in: the agents working here and the sandboxes they control
            // (docs/design/cloud-sandboxes.md §10.7).
            if (workspace.signedIn) ComputerAgentsGroup(host)

            if (host.isCloudComputer) {
                // A Cloud computer of the account (MC2): its agents'
                // sign-ins, and Start or Stop.
                AgentsGroup(host)
                workspace.accountComputer(host)?.let { CloudPowerGroup(it) }
            }

            val pairedByHand = host.paired && !host.isCloudComputer
            PhoneAccess(host)

            GroupLabel("Connection")
            val connection = mutableListOf<@Composable () -> Unit>()
            if (host.onAccount) {
                connection += {
                    SettingsRow {
                        Text("Halterio account", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                        Text("Signed in", style = ui(15f), color = Palette.muted)
                    }
                }
            }
            if (host.paired) {
                connection += {
                    SettingsRow {
                        Text("This computer’s key", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                        Text(host.fingerprint, style = uiMono(13.5f, FontWeight.Medium), color = Palette.muted)
                    }
                }
                for (address in host.addresses) {
                    connection += {
                        SettingsRow { Text(address, style = uiMono(13f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis) }
                    }
                }
            }
            SettingsGroup(rows = connection)
            Text(
                connectionNote(host), style = ui(12.5f), color = Palette.faint,
                modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp),
            )

            if (pairedByHand) {
                SettingsGroup(
                    Modifier.padding(top = 24.dp),
                    rows = listOf {
                        SettingsRow(onClick = { confirmForget = true }) {
                            Text("Forget this computer", style = ui(15f, FontWeight.Medium), color = Palette.danger)
                        }
                    },
                )
                Text(
                    if (host.onAccount) {
                        "The phone deletes its key and reaches ${host.name} through your Halterio account instead. " +
                            "${host.name} keeps listing this phone until you revoke it there."
                    } else {
                        "The phone deletes its key. ${host.name} keeps listing this phone until you revoke it there."
                    },
                    style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp),
                )
            }
            Spacer(Modifier.height(40.dp))
        }
        if (confirmForget) {
            AlertDialog(
                onDismissRequest = { confirmForget = false },
                title = { Text("Forget ${host.name}?", style = ui(18f, FontWeight.SemiBold)) },
                text = {
                    Text(
                        if (host.onAccount) {
                            "This phone goes on reaching it through your Halterio account."
                        } else {
                            "Its sessions disappear from this phone. Pair again to get them back."
                        },
                        style = ui(14f),
                    )
                },
                confirmButton = {
                    TextButton({
                        confirmForget = false
                        app.pop()
                        val live = app.live
                        if (live != null) live.forget(host.id) else workspace.forget(host.id)
                    }) { Text("Forget", color = Palette.danger, style = ui(15f, FontWeight.SemiBold)) }
                },
                dismissButton = { TextButton({ confirmForget = false }) { Text("Cancel", color = Palette.text, style = ui(15f)) } },
                containerColor = Palette.panel,
            )
        }
    }
}

/** Keep the source with the permissions, even when the computer is offline. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PhoneAccess(host: Host) {
    val app = LocalApp.current
    val live = app.live
    val scope = rememberCoroutineScope()
    var refreshing by remember(host.id) { mutableStateOf(false) }
    suspend fun refresh() {
        refreshing = true
        try {
            live?.refreshAccess(host.id)
        } finally {
            refreshing = false
        }
    }
    // Connecting and reconnecting trigger their own reads. Recomposition must not poll the computer.
    LaunchedEffect(host.id) { if (host.link.isOnline && live != null) refresh() }
    Row(
        modifier = Modifier.fillMaxWidth().padding(start = 22.dp, end = 16.dp, top = 16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(
            "Access for this phone", style = ui(15f, FontWeight.SemiBold), color = Palette.text,
            modifier = Modifier.weight(1f).semantics { heading() },
        )
        if (live != null && host.link.isOnline) {
            TextButton(onClick = { scope.launch { refresh() } }, enabled = !refreshing) {
                Text(if (refreshing) "Refreshing…" else "Refresh", style = ui(14f, FontWeight.Medium), color = if (refreshing) Palette.muted else Palette.accent)
            }
        }
    }
    val note = when (host.scopeSource) {
        ScopeSource.Host -> "Last reported by this computer."
        ScopeSource.Pairing -> "Saved at pairing. Access may have changed."
        ScopeSource.AccountDefault -> "Unconfirmed permissions show the defaults for this phone."
    }
    Text(
        if (host.link is LinkState.Offline) "Offline. $note" else note, style = ui(13f), color = Palette.muted,
        modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 4.dp, bottom = 10.dp),
    )
    val showCloud = app.workspace.signedIn && !host.isCloudComputer
    SettingsGroup(
        rows = Scope.entries.filter { it != Scope.Cloud || showCloud }.map { permission ->
            @Composable {
                val confirmed = app.workspace.confirmedScope(host, permission)
                val allowed = confirmed ?: (permission in host.scopes)
                val current = confirmed != null
                val label = when {
                    current -> if (allowed) "Allowed" else "Not allowed"
                    host.scopeSource == ScopeSource.AccountDefault -> if (allowed) "Allowed by default" else "Off by default"
                    else -> if (allowed) "Was allowed" else "Wasn’t allowed"
                }
                SettingsRow {
                    Column(Modifier.weight(1f).semantics(mergeDescendants = true) {}, verticalArrangement = Arrangement.spacedBy(3.dp)) {
                        FlowRow(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
                            Text(permission.title, style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.padding(end = 8.dp))
                            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                                val color = if (allowed && current) Palette.success else Palette.muted
                                if (current) Icon(if (allowed) Icons.Rounded.Check else Icons.Rounded.Remove, null, tint = color, modifier = Modifier.size(16.dp))
                                Text(label, style = ui(13f, FontWeight.Medium), color = color)
                            }
                        }
                        Text(permission.summary, style = ui(13f), color = Palette.muted)
                    }
                }
            }
        },
    )
    if (!host.isCloudComputer) {
        Text(
            "Change access on ${host.name} in Settings → Remote access.", style = ui(13f), color = Palette.muted,
            modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp),
        )
    }
}

/** The route to a computer is independent of the permissions it grants. */
private fun connectionNote(host: Host): String = when {
    host.isCloudComputer ->
        "This phone connects directly to your Cloud computer with end-to-end encryption."
    host.onAccount && host.paired ->
        "Paired, and signed in to your Halterio account. The phone uses the pairing when it can reach ${host.name} directly, and your account otherwise."
    host.onAccount -> "This phone connects through your Halterio account."
    else -> "Paired with this phone, encrypted end to end."
}

/** Start or Stop on a Cloud computer's own page. */
@Composable
private fun CloudPowerGroup(computer: CloudComputer) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    val status = computer.status
    GroupLabel("Cloud computer")
    SettingsGroup(
        rows = listOf {
            SettingsRow {
                Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                    Text(status.label, style = ui(15f, FontWeight.Medium), color = Palette.text)
                    computer.sizeLabel?.let { Text(it, style = ui(12.5f), color = Palette.faint) }
                }
                if (status.busy) {
                    CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
                } else if (status.canStart) {
                    CapsuleButton("Start", { scope.launch { workspace.accountCloudComputer(CloudAction.Start, computer.id) } }, kind = ButtonKind.Primary)
                } else if (status.canStop) {
                    CapsuleButton("Stop", { scope.launch { workspace.accountCloudComputer(CloudAction.Stop, computer.id) } }, kind = ButtonKind.Secondary)
                }
            }
        },
    )
    val error = workspace.cloudErrors[computer.id]
    Text(
        error ?: cloudComputerIdleText(workspace.cloudUse),
        style = ui(12.5f), color = if (error != null) Palette.danger else Palette.faint,
        modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp),
    )
}
