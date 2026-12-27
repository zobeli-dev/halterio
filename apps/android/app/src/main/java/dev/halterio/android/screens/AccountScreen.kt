package dev.halterio.android.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.OpenInNew
import androidx.compose.material.icons.outlined.Key
import androidx.compose.material.icons.outlined.LockOpen
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material.icons.rounded.GppGood
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalUriHandler
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.account.AccountLockState
import dev.halterio.android.account.AccountMember
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ScreenHeader
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.ui
import dev.halterio.android.model.HalterioSite
import dev.halterio.android.model.cloudProviders
import kotlinx.coroutines.launch

/**
 * Settings → Account: the badge, the workspace and its cloud provider, the
 * account's devices, account lock, Sign out and where to delete the account
 * (docs/design/mobile-app.md §4.10, one-connection-model.md §6). Port of the
 * iOS `AccountScreen`.
 */
@Composable
fun AccountScreen() {
    val app = LocalApp.current
    val account = app.account
    val browser = LocalUriHandler.current
    var confirmSignOut by remember { mutableStateOf(false) }
    var showsProviders by remember { mutableStateOf(false) }
    val info = account.info

    Column(Modifier.fillMaxSize().background(Palette.canvas)) {
        ScreenHeader("Account", onBack = { app.pop() }, centered = true)
        Column(Modifier.verticalScroll(rememberScrollState()).navigationBarsPadding()) {
            if (info != null && account.isSignedIn) {
                HalterioBadge(info, account.lock, Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp))

                AccountAttention()

                Spacer(Modifier.height(22.dp))
                // Where its Cloud runs; an older edge has none.
                val providers = app.workspace.cloudProviders
                SettingsGroup(
                    rows = buildList {
                        add {
                            SettingsRow {
                                Text("Workspace", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                                Text(info.workspaceName, style = ui(15f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                        }
                        if (providers != null) {
                            add {
                                SettingsRow(onClick = { showsProviders = true }) {
                                    Text("Cloud provider", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                                    Text(
                                        providers.connections.joinToString { it.name }.ifEmpty { "None" }, style = ui(15f), color = Palette.muted,
                                        maxLines = 1, overflow = TextOverflow.Ellipsis,
                                    )
                                    Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
                                }
                            }
                        }
                    },
                )

                account.lock?.takeIf { it.available }?.let { lock ->
                    Devices(lock)
                    LockGroup(lock)
                }

                Spacer(Modifier.height(26.dp))
                SettingsGroup(
                    rows = listOf {
                        SettingsRow(onClick = { confirmSignOut = true }) {
                            Text("Sign out", style = ui(15f, FontWeight.Medium), color = Palette.danger)
                        }
                    },
                )
                AccountFootnote("Signing out takes this phone off your account. Computers you paired stay.")

                Spacer(Modifier.height(26.dp))
                SettingsGroup(
                    rows = listOf {
                        SettingsRow(onClick = { runCatching { browser.openUri(HalterioSite.DELETE_ACCOUNT) } }) {
                            Text("Delete account…", style = ui(15f, FontWeight.Medium), color = Palette.danger, modifier = Modifier.weight(1f))
                            Icon(Icons.AutoMirrored.Rounded.OpenInNew, "Opens halterio.com", tint = Palette.faint, modifier = Modifier.size(16.dp))
                        }
                    },
                )
                AccountFootnote("Deletes your account and everything synced with it. It opens halterio.com, which says what goes before anything happens.")
                Spacer(Modifier.height(40.dp))
            }
        }
    }

    if (showsProviders) CloudProviderSheet { showsProviders = false }
    if (confirmSignOut) {
        AlertDialog(
            onDismissRequest = { confirmSignOut = false },
            title = { Text("Sign out of Halterio on this phone?", style = ui(18f, FontWeight.SemiBold)) },
            text = {
                Text(
                    "Computers you paired stay. The account’s other computers and its Cloud computers go from this phone.",
                    style = ui(14f),
                )
            },
            confirmButton = {
                TextButton({
                    confirmSignOut = false
                    account.signOut()
                }) { Text("Sign out", color = Palette.danger, style = ui(15f, FontWeight.SemiBold)) }
            },
            dismissButton = { TextButton({ confirmSignOut = false }) { Text("Cancel", color = Palette.text, style = ui(15f)) } },
            containerColor = Palette.panel,
            titleContentColor = Palette.text,
            textContentColor = Palette.muted,
        )
    }
}

@Composable
private fun Devices(lock: AccountLockState) {
    if (lock.members.isEmpty()) return
    GroupLabel("Devices")
    SettingsGroup(
        rows = lock.members.map { member ->
            @Composable {
                Box(Modifier.padding(vertical = 6.dp)) {
                    SettingsRow {
                        Icon(deviceKindIcon(member.kind), null, tint = Palette.muted, modifier = Modifier.size(22.dp))
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(
                                member.displayName, style = ui(15f, FontWeight.Medium), color = Palette.text,
                                maxLines = 1, overflow = TextOverflow.Ellipsis,
                            )
                            Text(member.detail, style = ui(12.5f), color = Palette.faint, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        }
                        MemberStatus(member)
                    }
                }
            }
        },
    )
    AccountFootnote(
        if (lock.enabled) {
            "Every device signed in to your account. A new one joins once one of yours approves it."
        } else {
            "Every device signed in to your account."
        },
    )
}

@Composable
private fun LockGroup(lock: AccountLockState) {
    val account = LocalApp.current.account
    val scope = rememberCoroutineScope()
    var busy by remember { mutableStateOf(false) }
    var turningOff by remember { mutableStateOf(false) }
    if (turningOff) {
        TurnOffLockDialog({ turningOff = false }) {
            busy = true
            scope.launch {
                try {
                    account.disableLock()
                } finally {
                    busy = false
                }
            }
        }
    }
    GroupLabel("Account lock")
    SettingsGroup(
        rows = buildList {
            add {
                Box(Modifier.padding(vertical = 6.dp)) {
                    SettingsRow {
                        Icon(
                            if (lock.enabled) Icons.Rounded.GppGood else Icons.Outlined.LockOpen, null,
                            tint = if (lock.enabled) Palette.success else Palette.muted, modifier = Modifier.size(22.dp),
                        )
                        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
                            Text(if (lock.enabled) "On" else "Off", style = ui(15f, FontWeight.Medium), color = Palette.text)
                            Text(
                                if (lock.enabled) {
                                    "New devices need approval from one of yours."
                                } else {
                                    "A device joins as soon as you sign in on it. Turn this on so a new one also needs approval from one of yours."
                                },
                                style = ui(12.5f), color = Palette.faint,
                            )
                        }
                        if (!lock.enabled) {
                            CapsuleButton(
                                "Turn on",
                                {
                                    busy = true
                                    scope.launch {
                                        try {
                                            account.enableLock()
                                        } finally {
                                            busy = false
                                        }
                                    }
                                },
                                kind = ButtonKind.Secondary, enabled = !busy,
                            )
                        } else if (lock.approved) {
                            CapsuleButton("Turn off", { turningOff = true }, kind = ButtonKind.Secondary, enabled = !busy)
                        }
                    }
                }
            }
            if (lock.enabled) {
                add {
                    SettingsRow {
                        Icon(Icons.Outlined.Key, null, tint = Palette.muted, modifier = Modifier.size(22.dp))
                        Text("Recovery code", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                        Text(
                            if (lock.hasRecoveryCode) "Set" else "None", style = ui(15f),
                            color = if (lock.hasRecoveryCode) Palette.muted else Palette.warning,
                        )
                    }
                }
            }
        },
    )
}

/** "This phone", "Approved", "Waiting" (amber) or nothing. */
@Composable
private fun MemberStatus(member: AccountMember) {
    when {
        member.isThisDevice -> Pill("This phone", Color.White.copy(alpha = 0.10f), Palette.text)
        member.status == AccountMember.Status.Approved -> Pill("Approved", Palette.success.copy(alpha = 0.13f), Palette.success)
        member.status == AccountMember.Status.Waiting -> Pill("Waiting", Palette.needsYou.copy(alpha = 0.15f), Palette.needsYou)
        else -> Unit
    }
}

@Composable
private fun Pill(text: String, fill: Color, color: Color) {
    Box(
        Modifier.height(22.dp).clip(CircleShape).background(fill).padding(horizontal = 8.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(text, style = ui(11.5f, FontWeight.SemiBold), color = color, maxLines = 1)
    }
}
