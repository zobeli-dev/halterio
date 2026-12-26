package dev.halterio.android.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ui
import dev.halterio.android.link.ffi.hiveProposalHint
import dev.halterio.android.link.ffi.hiveProposalTitle
import dev.halterio.android.model.HiveProposal
import dev.halterio.android.model.hiveProposalPlaces
import dev.halterio.android.model.hiveProposer

/**
 * A bug's proposal of another bug in its transcript (docs/design/hive.md §7):
 * the face, the name, what it would be for and where it would work. The phone
 * doesn't make bugs, so instead of the desktop's "Review and create…" it says
 * where to make it. Everything on it is agent text the host clipped: shown as
 * text, never as a link. Port of the iOS `HiveProposalCard`.
 */
@Composable
fun HiveProposalCard(proposal: HiveProposal, sessionId: String) {
    val workspace = LocalApp.current.workspace
    val shape = RoundedCornerShape(16.dp)
    SelectionContainer {
        Column(
            verticalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.fillMaxWidth().background(Palette.panel, shape).border(1.dp, Palette.edge, shape)
                .padding(14.dp).semantics(mergeDescendants = true) {},
        ) {
            Text(hiveProposalTitle(workspace.hiveProposer(sessionId)), style = ui(12.5f, FontWeight.Medium), color = Palette.muted)
            Row(verticalAlignment = Alignment.Top, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                HiveFaceView(proposal.species ?: "ant", 40.dp)
                Column(verticalArrangement = Arrangement.spacedBy(3.dp)) {
                    Text(proposal.name, style = ui(16f, FontWeight.SemiBold), color = Palette.text)
                    proposal.purpose?.takeIf { it.isNotEmpty() }?.let { Text(it, style = ui(14f), color = Palette.muted) }
                    Text(workspace.hiveProposalPlaces(proposal), style = ui(13f), color = Palette.faint)
                }
            }
            Text(hiveProposalHint(), style = ui(13f), color = Palette.faint)
        }
    }
}
