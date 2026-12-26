package dev.halterio.android.screens

import androidx.compose.animation.core.animateFloatAsState
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.clickable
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
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.AccountCircle
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.focus.FocusRequester
import androidx.compose.ui.focus.focusRequester
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardCapitalization
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.account.AccountModel
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.GroupLabel
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.SettingsGroup
import dev.halterio.android.design.SettingsRow
import dev.halterio.android.design.ui

/**
 * Settings → Halterio account: the badge, which opens Settings → Account, and
 * what account lock needs now; or Sign in (docs/design/mobile-app.md §4.10).
 * Port of the iOS `AccountSection`.
 */
@Composable
fun AccountSection() {
    val app = LocalApp.current
    val account = app.account
    val context = LocalContext.current
    val info = account.info

    GroupLabel("Halterio account")
    if (info != null && account.isSignedIn) {
        // The badge presses in a little, like a card.
        val interaction = remember { MutableInteractionSource() }
        val pressed by interaction.collectIsPressedAsState()
        val scale by animateFloatAsState(if (pressed) 0.98f else 1f, tween(150), label = "badge")
        HalterioBadge(
            info, account.lock, compact = true,
            modifier = Modifier.padding(horizontal = 16.dp).graphicsLayer { scaleX = scale; scaleY = scale }
                .clickable(interaction, null, role = Role.Button, onClickLabel = "Opens your account") { app.select(AppModel.Route.Account) },
        )
        AccountAttention()
    } else {
        SettingsGroup(
            rows = listOf {
                SettingsRow(onClick = { account.signIn(context) }, enabled = account.phase == AccountModel.Phase.SignedOut) {
                    Icon(Icons.Rounded.AccountCircle, null, tint = Palette.muted, modifier = Modifier.size(22.dp))
                    Text("Sign in to Halterio", style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
                    if (account.phase == AccountModel.Phase.SigningIn) {
                        CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
                    } else {
                        Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
                    }
                }
            },
        )
        account.error?.let {
            Text(it, style = ui(12.5f), color = Palette.danger, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp))
        }
        AccountFootnote(
            "Signed in, this phone reaches every computer on your account and its Cloud computers. Pairing a computer needs no account.",
        )
    }
}

@Composable
internal fun AccountFootnote(text: String) {
    Text(text, style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp))
}

/**
 * "Sign in to Halterio" where there is nothing to show yet: the Computers
 * tab, the empty Sessions list, New session with no computer.
 */
@Composable
fun SignInButton(modifier: Modifier = Modifier, dashed: Boolean = false) {
    val account = LocalApp.current.account
    val context = LocalContext.current
    if (account.isSignedIn) return
    val idle = account.phase == AccountModel.Phase.SignedOut
    Column(modifier, horizontalAlignment = Alignment.CenterHorizontally, verticalArrangement = Arrangement.spacedBy(6.dp)) {
        if (dashed) {
            DashedButton(
                "Sign in to Halterio", Icons.Rounded.AccountCircle, enabled = idle,
                busy = account.phase == AccountModel.Phase.SigningIn,
            ) { account.signIn(context) }
        } else {
            CapsuleButton("Sign in to Halterio", { account.signIn(context) }, kind = ButtonKind.Secondary, height = 46.dp, enabled = idle)
        }
        account.error?.let {
            Text(
                it, style = ui(12.5f), color = Palette.danger, textAlign = TextAlign.Center,
                modifier = Modifier.padding(horizontal = if (dashed) 6.dp else 32.dp),
            )
        }
    }
}

/** A dashed outline card for something to add: pair a computer, sign in, add a Cloud computer. */
@Composable
fun DashedButton(title: String, icon: ImageVector, enabled: Boolean = true, busy: Boolean = false, onClick: () -> Unit) {
    val dash = remember { PathEffect.dashPathEffect(floatArrayOf(14f, 11f)) }
    Row(
        horizontalArrangement = Arrangement.spacedBy(8.dp, Alignment.CenterHorizontally),
        verticalAlignment = Alignment.CenterVertically,
        modifier = Modifier.fillMaxWidth().heightIn(min = 52.dp).clip(RoundedCornerShape(16.dp))
            .drawBehind {
                drawRoundRect(
                    Color.White.copy(alpha = 0.16f), cornerRadius = CornerRadius(16.dp.toPx()),
                    style = Stroke(1.5.dp.toPx(), pathEffect = dash),
                )
            }
            .clickable(enabled = enabled, role = Role.Button, onClick = onClick),
    ) {
        if (busy) {
            CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(16.dp))
        } else {
            Icon(icon, null, tint = Palette.text, modifier = Modifier.size(18.dp))
        }
        Text(title, style = ui(15f, FontWeight.SemiBold), color = Palette.text)
    }
}

/**
 * After sign-in, when the account has several workspaces or none yet: choose
 * one, or name the first.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun WorkspaceSheet(onDismiss: () -> Unit) {
    val account = LocalApp.current.account
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    var name by remember { mutableStateOf("") }
    val focus = remember { FocusRequester() }
    val creating = account.workspaces.isEmpty()
    fun create() {
        if (!account.working && name.isNotBlank()) account.createWorkspace(name)
    }

    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = state,
        containerColor = Palette.canvas,
        shape = RoundedCornerShape(topStart = Metrics.sheetRadius, topEnd = Metrics.sheetRadius),
    ) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().imePadding().padding(bottom = 28.dp)) {
            Text(
                if (creating) "Create your workspace" else "Choose a workspace", style = ui(22f, FontWeight.Bold), color = Palette.text,
                modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 8.dp),
            )
            Text(
                if (creating) {
                    "A workspace holds your computers and sessions. You can invite people to it later."
                } else {
                    "Your account belongs to more than one. This phone shows one at a time."
                },
                style = ui(14.5f), color = Palette.muted, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 6.dp),
            )
            if (creating) {
                Box(
                    Modifier.padding(start = 16.dp, end = 16.dp, top = 20.dp).fillMaxWidth().heightIn(min = 50.dp)
                        .background(Palette.panel, RoundedCornerShape(14.dp)).padding(horizontal = 14.dp),
                    contentAlignment = Alignment.CenterStart,
                ) {
                    if (name.isEmpty()) Text("Workspace name", style = ui(16f), color = Palette.faint)
                    BasicTextField(
                        name, { name = it }, singleLine = true, textStyle = ui(16f).copy(color = Palette.text),
                        cursorBrush = SolidColor(Palette.accent),
                        keyboardOptions = KeyboardOptions(capitalization = KeyboardCapitalization.Words, imeAction = ImeAction.Done),
                        keyboardActions = KeyboardActions(onDone = { create() }),
                        modifier = Modifier.fillMaxWidth().focusRequester(focus),
                    )
                }
                CapsuleButton(
                    "Create workspace", ::create,
                    Modifier.padding(start = 16.dp, end = 16.dp, top = 14.dp),
                    kind = ButtonKind.Primary, height = 48.dp, expand = true, enabled = !account.working && name.isNotBlank(),
                )
                LaunchedEffect(Unit) { runCatching { focus.requestFocus() } }
            } else {
                SettingsGroup(
                    Modifier.padding(top = 20.dp),
                    rows = account.workspaces.map { org ->
                        @Composable {
                            SettingsRow(onClick = { account.choose(org) }, enabled = !account.working) {
                                Text(
                                    org.name.ifEmpty { "Workspace" }, style = ui(15f, FontWeight.Medium), color = Palette.text,
                                    maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f),
                                )
                                Icon(Icons.Rounded.ChevronRight, null, tint = Palette.faint, modifier = Modifier.size(18.dp))
                            }
                        }
                    },
                )
            }
            account.error?.let {
                Text(it, style = ui(13f), color = Palette.danger, modifier = Modifier.padding(start = 22.dp, end = 22.dp, top = 12.dp))
            }
        }
    }
}
