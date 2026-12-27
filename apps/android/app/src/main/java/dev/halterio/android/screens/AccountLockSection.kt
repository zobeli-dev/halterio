package dev.halterio.android.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ColumnScope
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Cloud
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.Language
import androidx.compose.material.icons.outlined.Laptop
import androidx.compose.material.icons.outlined.Shield
import androidx.compose.material.icons.outlined.Smartphone
import androidx.compose.material3.AlertDialog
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
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.account.ACCOUNT_LOCK_OFF_COPY
import dev.halterio.android.account.AccountLockState
import dev.halterio.android.account.LockConfirmCard
import dev.halterio.android.account.AccountMember
import dev.halterio.android.account.JoinRequest
import dev.halterio.android.account.approverNames
import dev.halterio.android.account.joinCodeGroups
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import kotlinx.coroutines.launch

/**
 * Account lock on the phone (docs/design/one-connection-model.md §6), as
 * cards that need the person, on top of Settings and on the Account screen: a
 * device waiting to join with its code, Deny and Approve, and "Turn off
 * account lock" for who would rather not be asked; this phone's own wait with
 * its code, where to approve it and a recovery code field; a new recovery
 * code, shown once. Port of the iOS `AccountAttention`.
 */
@Composable
fun AccountAttention() {
    val account = LocalApp.current.account
    val lock = account.lock ?: return
    if (!account.isSignedIn) return
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var denying by remember { mutableStateOf<JoinRequest?>(null) }
    var turningOff by remember { mutableStateOf(false) }
    fun run(work: suspend () -> Unit) {
        busy = true
        scope.launch {
            try {
                work()
            } finally {
                busy = false
            }
        }
    }

    Column(Modifier.padding(top = 12.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
        account.recoveryCode?.let { code -> RecoveryCodeCard(code) { account.recoveryCode = null } }
        when (val card = lock.card) {
            is AccountLockState.Card.On -> {
                card.requests.forEach { request ->
                    JoinRequestCard(request, busy, deny = { denying = request }, approve = { run { account.approveJoin(request) } })
                }
                if (card.requests.isNotEmpty()) {
                    CapsuleButton(
                        "Turn off account lock", { turningOff = true }, Modifier.align(Alignment.CenterHorizontally),
                        kind = ButtonKind.Ghost, enabled = !busy,
                    )
                }
            }
            is AccountLockState.Card.Waiting -> WaitingCard(card.code, lock.approvers)
            is AccountLockState.Card.Confirm -> ConfirmLockCard(card.lock, busy) { run { account.confirmLock(card.lock) } }
            AccountLockState.Card.Hidden, AccountLockState.Card.Off -> Unit
        }
        account.lockError?.let {
            Text(it, style = ui(12.5f), color = Palette.danger, modifier = Modifier.fillMaxWidth().padding(horizontal = 22.dp))
        }
    }
    if (turningOff) TurnOffLockDialog({ turningOff = false }) { run { account.disableLock() } }
    denying?.let { request ->
        AlertDialog(
            onDismissRequest = { denying = null },
            title = { Text("Deny ${request.displayName}?", style = ui(18f, FontWeight.SemiBold)) },
            text = { Text("Deny it if you didn’t just sign in on it. It can’t ask again.", style = ui(14f)) },
            confirmButton = {
                TextButton(onClick = { denying = null; run { account.denyJoin(request) } }) {
                    Text("Deny", color = Palette.danger, style = ui(15f, FontWeight.SemiBold))
                }
            },
            dismissButton = { TextButton(onClick = { denying = null }) { Text("Cancel", color = Palette.text, style = ui(15f)) } },
            containerColor = Palette.panel,
            titleContentColor = Palette.text,
            textContentColor = Palette.muted,
        )
    }
}

/** "Turn off account lock?", asked before it's turned off. */
@Composable
fun TurnOffLockDialog(dismiss: () -> Unit, turnOff: () -> Unit) {
    AlertDialog(
        onDismissRequest = dismiss,
        title = { Text("Turn off account lock?", style = ui(18f, FontWeight.SemiBold)) },
        text = { Text(ACCOUNT_LOCK_OFF_COPY, style = ui(14f)) },
        confirmButton = {
            TextButton(onClick = { dismiss(); turnOff() }) {
                Text("Turn off", color = Palette.text, style = ui(15f, FontWeight.SemiBold))
            }
        },
        dismissButton = { TextButton(onClick = dismiss) { Text("Cancel", color = Palette.text, style = ui(15f)) } },
        containerColor = Palette.panel,
        titleContentColor = Palette.text,
        textContentColor = Palette.muted,
    )
}

/** The warm card every account-lock prompt sits on ("Needs you"). */
@Composable
fun AttentionCard(content: @Composable ColumnScope.() -> Unit) {
    val shape = RoundedCornerShape(Metrics.cardRadius)
    Column(
        verticalArrangement = Arrangement.spacedBy(14.dp),
        modifier = Modifier.padding(horizontal = 16.dp).fillMaxWidth()
            .background(Palette.requestFill, shape)
            .border(1.dp, Palette.requestEdge, shape)
            .padding(16.dp),
        content = content,
    )
}

/** The icon for a device kind (the iOS app's SF Symbols, in Material's outlined set). */
fun deviceKindIcon(kind: String): ImageVector = when (kind) {
    "phone" -> Icons.Outlined.Smartphone
    "browser" -> Icons.Outlined.Language
    "cloud" -> Icons.Outlined.Cloud
    else -> Icons.Outlined.Laptop
}

/** A device's icon on a tile, with the card's title and a line under it; [detail] is a third, fainter line. */
@Composable
fun DeviceHeading(icon: ImageVector, title: String, subtitle: String, detail: String? = null) {
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
        Box(
            Modifier.size(42.dp).background(Palette.needsYou.copy(alpha = 0.13f), RoundedCornerShape(12.dp)),
            contentAlignment = Alignment.Center,
        ) {
            Icon(icon, null, tint = Palette.needsYou, modifier = Modifier.size(22.dp))
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(title, style = ui(16f, FontWeight.SemiBold), color = Palette.text, maxLines = 2, overflow = TextOverflow.Ellipsis)
            Text(subtitle, style = ui(13f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (detail != null) {
                Text(detail, style = ui(12f), color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis)
            }
        }
    }
}

/** The inset plate a code sits on. */
private fun Modifier.codePlate(): Modifier {
    val shape = RoundedCornerShape(12.dp)
    return fillMaxWidth().heightIn(min = 54.dp)
        .background(Color.Black.copy(alpha = 0.22f), shape)
        .border(1.dp, Color.White.copy(alpha = 0.06f), shape)
}

/** A join code in its groups, large, on an inset plate. */
@Composable
fun JoinCodeView(code: String) {
    val groups = joinCodeGroups(code)
    SelectionContainer {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.codePlate().padding(horizontal = 18.dp).clearAndSetSemantics { contentDescription = "Code $code" },
        ) {
            groups.forEachIndexed { index, group ->
                if (index > 0) Spacer(Modifier.weight(1f).widthIn(min = 6.dp))
                Text(group, style = uiMono(20f, FontWeight.SemiBold), color = Palette.text, maxLines = 1)
            }
        }
    }
}

/** "MacBook Pro wants to join your account": its code, Deny and Approve. */
@Composable
fun JoinRequestCard(request: JoinRequest, busy: Boolean, deny: () -> Unit, approve: () -> Unit) {
    AttentionCard {
        DeviceHeading(deviceKindIcon(request.kind), request.displayName, "wants to join your account", request.detail)
        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
            JoinCodeView(request.code)
            Text("Approve it only if ${request.displayName} shows this code.", style = ui(12.5f), color = Palette.faint)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            CapsuleButton("Deny", deny, Modifier.weight(1f), kind = ButtonKind.Secondary, height = 44.dp, expand = true, enabled = !busy)
            CapsuleButton("Approve", approve, Modifier.weight(1f), kind = ButtonKind.Primary, height = 44.dp, expand = true, enabled = !busy)
        }
    }
}

/** This phone waits: where to approve it, its code, and the recovery code. */
@Composable
fun WaitingCard(code: String, approvers: List<AccountMember>) {
    val account = LocalApp.current.account
    val scope = rememberCoroutineScope()
    var recovering by remember { mutableStateOf(false) }
    var typed by remember { mutableStateOf("") }
    var busy by remember { mutableStateOf(false) }
    val focus = remember { FocusRequester() }
    val names = approverNames(approvers)
    fun recover() {
        val entered = typed
        if (busy || entered.isBlank()) return
        busy = true
        scope.launch {
            try {
                account.recoverLock(entered)
            } finally {
                busy = false
            }
        }
    }

    AttentionCard {
        DeviceHeading(Icons.Outlined.Smartphone, "Approve this phone", "Account lock is on for your account")
        Text(
            names?.let { "Open Halterio on $it and approve this phone under Account lock. Check that it shows this code. If you’d rather not approve new devices, turn account lock off there instead." }
                ?: "None of your devices that could approve this phone is signed in. Use your recovery code.",
            style = ui(13.5f), color = Palette.muted,
        )
        if (names != null) JoinCodeView(code)
        if (recovering || names == null) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Box(
                    Modifier.fillMaxWidth().heightIn(min = 46.dp)
                        .background(Color.Black.copy(alpha = 0.22f), RoundedCornerShape(12.dp)).padding(horizontal = 14.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (typed.isEmpty()) Text("XXXX-XXXX-XXXX-XXXX-XXXX-XXXX", style = uiMono(14f), color = Palette.faint, maxLines = 1)
                    BasicTextField(
                        value = typed,
                        onValueChange = { typed = it },
                        singleLine = true,
                        textStyle = uiMono(14f).copy(color = Palette.text),
                        cursorBrush = SolidColor(Palette.accent),
                        keyboardOptions = KeyboardOptions(
                            capitalization = KeyboardCapitalization.Characters, autoCorrectEnabled = false,
                            keyboardType = KeyboardType.Ascii, imeAction = ImeAction.Go,
                        ),
                        keyboardActions = KeyboardActions(onGo = { recover() }),
                        modifier = Modifier.fillMaxWidth().focusRequester(focus).semantics { contentDescription = "Recovery code" },
                    )
                }
                CapsuleButton(
                    "Approve with recovery code", ::recover, kind = ButtonKind.Primary, height = 44.dp, expand = true,
                    enabled = !busy && typed.isNotBlank(), busy = busy,
                )
            }
            if (recovering) LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
        } else {
            CapsuleButton("Use a recovery code", { recovering = true }, kind = ButtonKind.Secondary, height = 44.dp, expand = true)
        }
    }
}

/** A lock turned on by a device this phone didn't know (F3-4): accept it here, or leave it. */
@Composable
fun ConfirmLockCard(card: LockConfirmCard, busy: Boolean, accept: () -> Unit) {
    AttentionCard {
        DeviceHeading(Icons.Outlined.Shield, card.title, "This phone keeps working as before")
        Text(card.body, style = ui(13.5f), color = Palette.muted)
        CapsuleButton("Accept", accept, Modifier.fillMaxWidth(), kind = ButtonKind.Primary, height = 44.dp, expand = true, enabled = !busy)
    }
}

/** A new recovery code, shown once. */
@Composable
fun RecoveryCodeCard(code: String, saved: () -> Unit) {
    val clipboard = LocalClipboardManager.current
    var copied by remember { mutableStateOf(false) }
    AttentionCard {
        DeviceHeading(Icons.Outlined.Key, "Save your recovery code", "It’s shown this once")
        Text(
            "With it, a new device can approve itself when none of yours is at hand. Keep it somewhere safe, like a password manager.",
            style = ui(13.5f), color = Palette.muted,
        )
        SelectionContainer {
            Box(Modifier.codePlate().padding(horizontal = 12.dp), contentAlignment = Alignment.Center) {
                Text(code, style = uiMono(16f, FontWeight.SemiBold), color = Palette.text, maxLines = 1, textAlign = TextAlign.Center)
            }
        }
        Row(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            CapsuleButton(
                if (copied) "Copied" else "Copy",
                { clipboard.setText(AnnotatedString(code)); copied = true },
                Modifier.weight(1f), kind = ButtonKind.Secondary, height = 44.dp, expand = true,
            )
            CapsuleButton("I saved it", saved, Modifier.weight(1f), kind = ButtonKind.Primary, height = 44.dp, expand = true)
        }
    }
}
