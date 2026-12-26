package dev.halterio.android.screens

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.rounded.ChevronRight
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.shadow
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.semantics.clearAndSetSemantics
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import dev.halterio.android.R
import dev.halterio.android.account.AccountLockState
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.AccountInfo
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.pow

private val badgeShape = RoundedCornerShape(20.dp)

/**
 * The Halterio badge: the account as a member pass (Settings and Settings →
 * Account). The mark, the name and address, and a line of facts,
 * over a field of amber dots that rises from one corner, the dot-matrix of the
 * wing spinner and the DMG. Port of the iOS `HalterioBadge`.
 *
 * [compact]: Settings shows it smaller, with a chevron: it opens the Account screen.
 */
@Composable
fun HalterioBadge(info: AccountInfo, lock: AccountLockState?, modifier: Modifier = Modifier, compact: Boolean = false) {
    val facts = buildList {
        add("Workspace" to info.workspaceName.ifEmpty { "—" })
        if (lock != null && lock.available) {
            add("Devices" to "${lock.deviceCount}")
            add("Lock" to if (lock.enabled) "On" else "Off")
        }
    }
    Box(
        modifier
            .fillMaxWidth()
            .shadow(14.dp, badgeShape, ambientColor = Color.Black, spotColor = Color.Black)
            .clip(badgeShape)
            .background(Brush.linearGradient(listOf(Color(0xFF353849), Palette.panel, Color(0xFF2A2C38))))
            .border(
                1.dp,
                Brush.linearGradient(
                    listOf(Palette.accent.copy(alpha = 0.45f), Color.White.copy(alpha = 0.08f), Color.White.copy(alpha = 0.05f)),
                    start = Offset(Float.POSITIVE_INFINITY, 0f), end = Offset(0f, Float.POSITIVE_INFINITY),
                ),
                badgeShape,
            )
            .clearAndSetSemantics {
                contentDescription = listOfNotNull(
                    "Halterio", info.label, info.email.takeIf { !info.name.isNullOrEmpty() },
                ).plus(facts.map { "${it.first} ${it.second}" }).joinToString(", ")
            },
    ) {
        DotField(Modifier.matchParentSize())
        // The glow behind the mark's corner.
        Canvas(Modifier.matchParentSize()) {
            drawRect(
                Brush.radialGradient(
                    listOf(Palette.accent.copy(alpha = 0.16f), Color.Transparent),
                    center = Offset(size.width, 0f), radius = 220.dp.toPx(),
                ),
            )
        }
        Column(
            verticalArrangement = Arrangement.SpaceBetween,
            modifier = Modifier.fillMaxWidth().heightIn(min = if (compact) 176.dp else 214.dp).padding(if (compact) 16.dp else 18.dp),
        ) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Image(painterResource(R.drawable.halterio_logo), null, Modifier.size(if (compact) 22.dp else 26.dp))
                Text(
                    "HALTERIO", style = ui(11.5f, FontWeight.Bold).copy(letterSpacing = 2.4.sp), color = Palette.muted,
                    modifier = Modifier.weight(1f),
                )
            }
            Column {
                Spacer(Modifier.height(if (compact) 18.dp else 30.dp))
                Text(
                    info.label, style = ui(if (compact) 21f else 25f, FontWeight.Bold), color = Palette.text,
                    maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
                if (!info.name.isNullOrEmpty()) {
                    Text(
                        info.email, style = ui(13.5f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis,
                        modifier = Modifier.padding(top = 2.dp),
                    )
                }
                Row(
                    verticalAlignment = Alignment.Bottom,
                    modifier = Modifier.fillMaxWidth().padding(top = if (compact) 14.dp else 20.dp),
                ) {
                    Row(Modifier.weight(1f), verticalAlignment = Alignment.Bottom, horizontalArrangement = Arrangement.spacedBy(18.dp)) {
                        facts.forEachIndexed { index, (label, value) ->
                            // The workspace yields first when the row runs out of room.
                            Fact(label, value, if (index == 0) Modifier.weight(1f, fill = false) else Modifier)
                        }
                    }
                    Spacer(Modifier.width(8.dp))
                    if (compact) {
                        Icon(
                            Icons.Rounded.ChevronRight, null, tint = Palette.faint,
                            modifier = Modifier.padding(bottom = 1.dp).size(20.dp),
                        )
                    } else {
                        Text(memberId(info.userId), style = uiMono(11f, FontWeight.Medium), color = Palette.faint, modifier = Modifier.padding(bottom = 1.dp))
                    }
                }
            }
        }
    }
}

@Composable
private fun Fact(label: String, value: String, modifier: Modifier = Modifier) {
    Column(modifier, verticalArrangement = Arrangement.spacedBy(2.dp)) {
        Text(label.uppercase(), style = ui(9.5f, FontWeight.SemiBold).copy(letterSpacing = 1.1.sp), color = Palette.faint, maxLines = 1)
        Text(value, style = ui(14f, FontWeight.SemiBold), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
    }
}

/** A short, stable number for the pass: the user id's last eight characters, in two groups. */
internal fun memberId(userId: String): String {
    val tail = userId.filter { it.isLetterOrDigit() }.takeLast(8).uppercase()
    if (tail.length != 8) return tail
    return "ID ${tail.take(4)} ${tail.takeLast(4)}"
}

/**
 * Amber dots on a grid, brightest at the top right and gone by the middle, a
 * few left out by a fixed hash so the field reads as printed, not drawn.
 */
@Composable
fun DotField(modifier: Modifier = Modifier) {
    Canvas(modifier) {
        val pitch = 9.dp.toPx()
        val reach = max(size.width, size.height) * 0.78f
        var row = 0
        var y = pitch / 2
        while (y < size.height) {
            var column = 0
            var x = pitch / 2
            while (x < size.width) {
                val distance = hypot(x - size.width, y)
                val fall = max(0f, 1 - distance / reach)
                // The same hash as the iOS badge's (64-bit), so both print the same field.
                val hash = (row.toLong() * 73_856_093L) xor (column.toLong() * 19_349_663L)
                if (fall > 0.02f && hash % 7 != 0L) {
                    val strength = fall.pow(1.6f)
                    val radius = (0.7f + 1.0f * strength).dp.toPx()
                    drawCircle(Palette.accent.copy(alpha = 0.08f + 0.5f * strength), radius, Offset(x, y))
                }
                x += pitch
                column += 1
            }
            y += pitch
            row += 1
        }
    }
}
