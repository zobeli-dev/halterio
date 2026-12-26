package dev.halterio.android.screens

import dev.halterio.android.model.cloudProviders
import dev.halterio.android.model.cloudUse
import dev.halterio.android.model.cloudSandboxPicture
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.Add
import androidx.compose.material.icons.rounded.Cloud
import androidx.compose.material.icons.rounded.CloudQueue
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
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.ui
import dev.halterio.android.link.ffi.CloudComputerStatus
import dev.halterio.android.link.ffi.cloudNotOfferedText
import dev.halterio.android.model.AccountCloud
import dev.halterio.android.model.CloudAction
import dev.halterio.android.model.CloudComputer
import dev.halterio.android.model.Host
import dev.halterio.android.model.LinkState
import dev.halterio.android.model.Workspace
import dev.halterio.android.model.accountCloudComputer
import dev.halterio.android.model.addCloudComputer
import dev.halterio.android.model.cloud
import dev.halterio.android.model.cloudComputer
import dev.halterio.android.model.cloudHost
import dev.halterio.android.model.needsCloudProvider
import dev.halterio.android.model.refreshAccountCloud
import dev.halterio.android.model.refreshCloud
import kotlinx.coroutines.launch

/**
 * The account's Cloud computers on the Computers tab
 * (docs/design/mobile-app.md §4.6). Signed in to Halterio, the list comes from
 * Halterio itself and the phone can add one, start and stop them, and reaches
 * each running one directly (MC2). Above them, the cloud provider they are made
 * at ([CloudProviderCard]) and the warning when many machines run; below them,
 * how agents use Cloud ([CloudUseCard]). Otherwise they come through the paired
 * computers that let this phone use Cloud (MC1): state, Start and Stop. Where
 * Cloud can't be offered, it says why instead of showing nothing. Port of the
 * iOS `CloudComputersSection`.
 */
@Composable
fun CloudComputersSection() {
    // Signed out there is no Cloud on the phone: only the paired computers.
    val cloud = LocalApp.current.workspace.accountCloud
    if (cloud != null) AccountCloudSection(cloud)
}

@Composable
private fun SectionLabel(text: String) {
    Text(text, style = ui(13f, FontWeight.Medium), color = Palette.muted, modifier = Modifier.padding(start = 6.dp, end = 6.dp, top = 14.dp))
}

@Composable
private fun CloudNote(text: String) {
    Row(
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.fillMaxWidth().background(Palette.panel, RoundedCornerShape(Metrics.cardRadius)).padding(14.dp),
    ) {
        Icon(Icons.Rounded.CloudQueue, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
        Text(text, style = ui(13.5f), color = Palette.muted, modifier = Modifier.weight(1f))
    }
}

// Signed in (MC2)

@Composable
private fun AccountCloudSection(cloud: AccountCloud) {
    val app = LocalApp.current
    val workspace = app.workspace
    val scope = rememberCoroutineScope()
    var choosingSize by remember { mutableStateOf(false) }
    var adding by remember { mutableStateOf(false) }
    var addError by remember { mutableStateOf<String?>(null) }
    fun add(machine: String?) {
        adding = true
        addError = null
        scope.launch {
            try {
                addError = workspace.addCloudComputer(machine)
            } finally {
                adding = false
            }
        }
    }

    LaunchedEffect(Unit) { workspace.refreshAccountCloud() }

    Column(verticalArrangement = Arrangement.spacedBy(10.dp)) {
        val picture = workspace.cloudSandboxPicture()
        if (cloud.loaded) {
            Row(verticalAlignment = Alignment.Bottom) {
                Box(Modifier.weight(1f)) { SectionLabel("Cloud computers") }
                // "3 sandboxes running", beside the computers.
                picture.summary?.let { Text(it, style = ui(13f), color = Palette.faint, modifier = Modifier.padding(horizontal = 6.dp)) }
            }
        }
        val providers = workspace.cloudProviders
        if (providers != null) {
            CloudProviderCard(providers)
        } else if (cloud.loaded && !cloud.available) {
            CloudNote(cloudNotOfferedText())
        }
        val use = workspace.cloudUse
        use?.warning?.let { CloudWarningCard(it) }
        for (computer in cloud.computers) {
            val host = workspace.cloudHost(computer.id)
            val sessions = workspace.threads.count { thread ->
                !thread.archived && ((host != null && thread.hostId == host.id) || (computer.deviceId != null && thread.computerId == computer.deviceId))
            }
            // What the phone is doing about a running computer it can't use yet.
            val note = when {
                !computer.status.running -> null
                computer.id in cloud.connecting -> "Connecting this phone…"
                host?.link == LinkState.Connecting -> "Connecting…"
                else -> null
            }
            CloudComputerCard(
                computer, sessions, note,
                summary = (computer.deviceId ?: host?.id)?.let { device -> picture.computers.firstOrNull { it.deviceId == device }?.summary },
                open = host?.let { { app.select(AppModel.Route.Computer(it.id)) } },
                start = { scope.launch { workspace.accountCloudComputer(CloudAction.Start, computer.id) } },
                stop = { scope.launch { workspace.accountCloudComputer(CloudAction.Stop, computer.id) } },
            )
        }
        if (cloud.canAdd) {
            DashedButton(if (adding) "Adding a Cloud computer…" else "Add a Cloud computer", Icons.Rounded.Add, enabled = !adding, busy = adding) {
                if (cloud.machines.size > 1) choosingSize = true else add(cloud.machines.firstOrNull()?.id)
            }
        } else {
            cloud.providers?.addNote?.let { CloudNote(it) }
        }
        addError?.let { Text(it, style = ui(12.5f), color = Palette.danger, modifier = Modifier.padding(horizontal = 6.dp)) }
        use?.let { CloudUseCard(it) }
        // An edge from before that: how many sandboxes run at once, and how many one session may have.
        picture.limit?.takeIf { cloud.loaded && !workspace.needsCloudProvider }?.let {
            Text(it, style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(horizontal = 6.dp))
        }
    }

    if (choosingSize) {
        AlertDialog(
            onDismissRequest = { choosingSize = false },
            title = { Text("Which size?", style = ui(18f, FontWeight.SemiBold)) },
            text = {
                Column {
                    // Many run already: said before one more, never in its way.
                    workspace.cloudUse?.warning?.let {
                        Text(it, style = ui(13.5f), color = Palette.muted, modifier = Modifier.padding(start = 8.dp, end = 8.dp, bottom = 6.dp))
                    }
                    for (machine in cloud.machines) {
                        Text(
                            "${machine.title} · ${machine.detail}", style = ui(15f, FontWeight.Medium), color = Palette.text,
                            modifier = Modifier.fillMaxWidth().clip(RoundedCornerShape(10.dp))
                                .clickable(role = Role.Button) {
                                    choosingSize = false
                                    add(machine.id)
                                }
                                .padding(horizontal = 8.dp, vertical = 14.dp),
                        )
                    }
                }
            },
            confirmButton = {},
            dismissButton = { TextButton({ choosingSize = false }) { Text("Cancel", color = Palette.text, style = ui(15f)) } },
            containerColor = Palette.panel,
            titleContentColor = Palette.text,
        )
    }
}

/** One Cloud computer: name and size, its state, Start or Stop. `open` makes the card a way into the computer's page. */
@Composable
private fun CloudComputerCard(
    computer: CloudComputer,
    sessions: Int,
    note: String? = null,
    /** "3 agents working · 2 sandboxes". */
    summary: String? = null,
    open: (() -> Unit)? = null,
    start: () -> Unit,
    stop: () -> Unit,
) {
    val workspace = LocalApp.current.workspace
    val status = computer.status
    val shape = RoundedCornerShape(Metrics.cardRadius)
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier.fillMaxWidth()
            .then(if (status.running) Modifier.matteGlass(GlassTint.Panel, shape) else Modifier.background(Palette.panel, shape))
            .clip(shape)
            .then(if (open != null) Modifier.clickable(onClickLabel = "Opens its page", onClick = open) else Modifier)
            .padding(14.dp),
    ) {
        Box(Modifier.size(42.dp).background(Color.White.copy(alpha = 0.07f), RoundedCornerShape(12.dp)), contentAlignment = Alignment.Center) {
            Icon(Icons.Rounded.Cloud, null, tint = if (status.running) Palette.text else Palette.muted, modifier = Modifier.size(20.dp))
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(computer.name, style = ui(16f, FontWeight.SemiBold), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                // The dot and the spinner share one box, so the state starts at the same place either way.
                StateMark(if (status.busy || note != null) null else dot(status))
                // One text: a narrow card (a tablet's sidebar) cuts the line at its end instead of each fact on its own.
                Text(
                    buildAnnotatedString {
                        withStyle(SpanStyle(color = if (status.running && note == null) Palette.success else Palette.muted)) { append(note ?: status.label) }
                        computer.sizeLabel?.let { append(" · $it") }
                        if (sessions > 0) append(" · $sessions session${if (sessions == 1) "" else "s"}")
                    },
                    style = ui(12.5f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
            summary?.let { Text(it, style = ui(12.5f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis) }
            workspace.cloudErrors[computer.id]?.let { Text(it, style = ui(12.5f), color = Palette.danger) }
        }
        if (status.canStart) {
            CapsuleButton("Start", start, Modifier.semantics { contentDescription = "Start ${computer.name}" }, kind = ButtonKind.Primary)
        } else if (status.canStop) {
            CapsuleButton("Stop", stop, Modifier.semantics { contentDescription = "Stop ${computer.name}" }, kind = ButtonKind.Secondary)
        }
    }
}

private fun dot(status: CloudComputerStatus): Color = when {
    status.running -> Palette.success
    status.label.startsWith("Couldn") -> Palette.danger
    else -> Palette.faint
}
