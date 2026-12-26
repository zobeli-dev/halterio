package dev.halterio.android.screens

import android.content.Intent
import android.net.Uri
import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.rounded.ArrowBack
import androidx.compose.material.icons.automirrored.rounded.CallMerge
import androidx.compose.material.icons.automirrored.rounded.CallSplit
import androidx.compose.material.icons.automirrored.rounded.AltRoute
import androidx.compose.material.icons.rounded.AutoAwesome
import androidx.compose.material.icons.rounded.Cancel
import androidx.compose.material.icons.rounded.CheckCircle
import androidx.compose.material.icons.rounded.Description
import androidx.compose.material.icons.rounded.Feedback
import androidx.compose.material.icons.rounded.KeyboardArrowDown
import androidx.compose.material.icons.rounded.Link
import androidx.compose.material.icons.rounded.MoreHoriz
import androidx.compose.material.icons.rounded.OpenInBrowser
import androidx.compose.material.icons.rounded.People
import androidx.compose.material.icons.rounded.Refresh
import androidx.compose.material.icons.rounded.Remove
import androidx.compose.material.icons.rounded.Schedule
import androidx.compose.material.icons.rounded.SkipNext
import androidx.compose.material.icons.rounded.Visibility
import androidx.compose.material.icons.rounded.WarningAmber
import androidx.compose.material.icons.rounded.WifiOff
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.rotate
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import dev.halterio.android.app.AppModel
import dev.halterio.android.app.LocalApp
import dev.halterio.android.design.Avatar
import dev.halterio.android.design.ButtonKind
import dev.halterio.android.design.CapsuleButton
import dev.halterio.android.design.DiffCounts
import dev.halterio.android.design.GlassTint
import dev.halterio.android.design.HalterioMenu
import dev.halterio.android.design.MarkdownBlocks
import dev.halterio.android.design.MarkdownInline
import dev.halterio.android.design.MatteSegmented
import dev.halterio.android.design.MenuItem
import dev.halterio.android.design.MenuSection
import dev.halterio.android.design.Metrics
import dev.halterio.android.design.Palette
import dev.halterio.android.design.ProjectChip
import dev.halterio.android.design.ScreenHeader
import dev.halterio.android.design.matteGlass
import dev.halterio.android.design.ui
import dev.halterio.android.design.uiMono
import dev.halterio.android.model.SafeLinks
import dev.halterio.android.model.AccessMode
import dev.halterio.android.model.ActivityItem
import dev.halterio.android.model.ChangeRequestAssessment
import dev.halterio.android.model.ChangeRequestCI
import dev.halterio.android.model.ChangeRequestCheck
import dev.halterio.android.model.ChangeRequestDetail
import dev.halterio.android.model.CiState
import dev.halterio.android.model.Formatting
import dev.halterio.android.model.Harness
import dev.halterio.android.model.HandoffPrompt
import dev.halterio.android.model.MergeMethod
import dev.halterio.android.model.ModelChoice
import dev.halterio.android.model.PullRequestHandoff
import dev.halterio.android.model.ThreadSummary
import kotlinx.coroutines.launch
import java.text.NumberFormat
import java.time.Instant

private data class StagedHandoff(
    val title: String,
    val prompt: String,
    val detail: ChangeRequestDetail,
    val hostId: String,
    /** The session linked to the PR, if any: the default destination. */
    val threadId: String?,
)

private enum class PrTab(val label: String) { Overview("Overview"), Activity("Activity") }

/**
 * One pull request, from `GetChangeRequest` on the computer that owns the
 * checkout. Actions don't call GitHub from the phone: they stage the desktop's
 * handoff prompts for an agent (`pull_request_handoff.rs`), and comments go
 * through `PostChangeRequestComment`.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun PullRequestScreen(url: String, hostId: String) {
    val app = LocalApp.current
    val workspace = app.workspace
    val context = LocalContext.current
    val scope = rememberCoroutineScope()
    val cached = workspace.changeRequests[url]
    val host = workspace.host(hostId)
    var tab by rememberSaveable { mutableStateOf(if (app.options.prTab == "Activity") PrTab.Activity else PrTab.Overview) }
    var staged by remember { mutableStateOf<StagedHandoff?>(null) }
    var showFiles by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    LaunchedEffect(url) { workspace.loadChangeRequest(url, hostId) }
    fun refresh() = scope.launch { workspace.loadChangeRequest(url, hostId, refresh = true) }

    Column(Modifier.fillMaxSize().background(Palette.canvas)) {
        ScreenHeader(
            title = cached?.let { "#${it.detail.number}" } ?: "Pull request",
            subtitle = cached?.detail?.repository ?: host?.name,
            onBack = { app.pop() },
        ) {
            Box {
                Box(
                    Modifier.size(Metrics.minTarget).clip(CircleShape).clickable(role = Role.Button, onClickLabel = "More") { menu = true },
                    contentAlignment = Alignment.Center,
                ) {
                    Box(Modifier.size(34.dp).matteGlass(GlassTint.Panel, CircleShape), contentAlignment = Alignment.Center) {
                        Icon(Icons.Rounded.MoreHoriz, "More", tint = Palette.text)
                    }
                }
                HalterioMenu(menu, { menu = false }) {
                    MenuItem("Open on GitHub", Icons.Rounded.OpenInBrowser) { menu = false; SafeLinks.pullRequest(url)?.let { open(context, it) } }
                    MenuItem("Copy link", Icons.Rounded.Link) { menu = false; copy(context, url) }
                    MenuItem("Refresh", Icons.Rounded.Refresh) { menu = false; refresh() }
                }
            }
        }
        val detail = cached?.detail
        val error = workspace.changeRequestErrors[url]
        when {
            detail != null -> {
                val thread = workspace.threadForPullRequest(url)
                val assessment = ChangeRequestAssessment(detail)
                val online = host?.link?.isOnline ?: false
                Box(Modifier.weight(1f)) {
                    PullToRefreshBox(url in workspace.changeRequestsLoading, { refresh() }) {
                        Column(Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(start = 18.dp, end = 18.dp, top = 14.dp, bottom = 140.dp)) {
                            if (error != null) StaleBanner(error, cached.fetchedAt)
                            StateLine(detail)
                            SelectionContainer {
                                Text(detail.title, style = ui(22f, FontWeight.SemiBold), color = Palette.text, modifier = Modifier.padding(top = 10.dp))
                            }
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                modifier = Modifier.padding(top = 14.dp),
                            ) {
                                Avatar(detail.author, 22.dp)
                                Text(detail.author, style = ui(14.5f, FontWeight.Medium), color = Palette.text)
                                Spacer(Modifier.weight(1f))
                                (workspace.listing(url)?.updatedAt ?: detail.lastActivity)?.let {
                                    Text("Updated ${Formatting.ago(it)}", style = ui(13f), color = Palette.faint)
                                }
                            }
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(6.dp),
                                modifier = Modifier.padding(top = 10.dp),
                            ) {
                                Text(detail.baseRefName, style = uiMono(12.5f), color = Palette.muted)
                                Icon(Icons.AutoMirrored.Rounded.ArrowBack, null, tint = Palette.muted, modifier = Modifier.size(12.dp))
                                Text(detail.headRefName, style = uiMono(12.5f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis)
                            }
                            MatteSegmented(tab, PrTab.entries, { it.label }, Modifier.padding(top = 18.dp)) { tab = it }
                            when (tab) {
                                PrTab.Overview -> {
                                    StatusCard(detail, assessment, online) { method ->
                                        staged = StagedHandoff(method.label, HandoffPrompt.merge(detail, method), detail, hostId, thread?.id)
                                    }
                                    Text("Description", style = ui(15f, FontWeight.Medium), color = Palette.muted, modifier = Modifier.padding(top = 24.dp, bottom = 10.dp))
                                    if (detail.body.isBlank()) {
                                        Text("No description provided.", style = ui(15f), color = Palette.faint)
                                    } else {
                                        MarkdownBlocks(detail.body)
                                    }
                                }
                                PrTab.Activity -> ActivityList(detail, url, hostId, online)
                            }
                        }
                    }
                    BottomBar(
                        Modifier.align(Alignment.BottomCenter), assessment, thread, online,
                        stage = { kind -> staged = StagedHandoff(kind.label, HandoffPrompt.make(kind, detail), detail, hostId, thread?.id) },
                        openThread = { thread?.let { app.push(AppModel.Route.Thread(it.id)) } },
                        showFiles = { showFiles = true },
                    )
                }
            }
            error != null -> Column(
                Modifier.fillMaxSize().padding(32.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.CenterVertically),
            ) {
                Icon(Icons.AutoMirrored.Rounded.CallSplit, null, tint = Palette.muted, modifier = Modifier.size(36.dp))
                Text("Couldn’t load the pull request", style = ui(18f, FontWeight.SemiBold), color = Palette.text)
                Text(error, style = ui(14f), color = Palette.muted)
                CapsuleButton("Try again", { refresh() }, height = 40.dp)
            }
            else -> Box(Modifier.fillMaxSize(), contentAlignment = Alignment.Center) {
                CircularProgressIndicator(color = Palette.muted, strokeWidth = 2.dp, modifier = Modifier.size(22.dp))
            }
        }
    }

    staged?.let { HandoffSheet(it) { staged = null } }
    if (showFiles) cached?.detail?.let { FilesSheet(it) { showFiles = false } }
}

/** Open a link from the computer in the browser: https only (MB-6). */
private fun open(context: android.content.Context, url: String) {
    val safe = SafeLinks.https(url) ?: return
    runCatching { context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(safe)).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
}

@Composable
private fun StateLine(detail: ChangeRequestDetail) {
    val number = NumberFormat.getIntegerInstance()
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(10.dp)) {
        PullRequestStateBadge(detail.lifecycle)
        // Exact counts here, as GitHub shows them; rows use the compact form.
        if (detail.additions > 0) Text("+${number.format(detail.additions)}", style = ui(13f, FontWeight.Medium), color = Palette.success)
        if (detail.deletions > 0) Text("−${number.format(detail.deletions)}", style = ui(13f, FontWeight.Medium), color = Palette.danger)
        Text("${detail.changedFileCount} ${if (detail.changedFileCount == 1) "file" else "files"}", style = ui(13f), color = Palette.muted)
    }
}

@Composable
private fun StaleBanner(message: String, fetchedAt: Instant) {
    val shape = RoundedCornerShape(14.dp)
    Row(
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        modifier = Modifier.padding(bottom = 14.dp).fillMaxWidth().background(Palette.requestFill, shape).border(1.dp, Palette.requestEdge, shape).padding(12.dp),
    ) {
        Icon(Icons.Rounded.WifiOff, null, tint = Palette.warning, modifier = Modifier.size(18.dp))
        Column(verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text("Showing what was loaded ${Formatting.ago(fetchedAt)}", style = ui(13.5f, FontWeight.SemiBold), color = Palette.text)
            Text(message, style = ui(12.5f), color = Palette.muted)
        }
    }
}

// Overview

@Composable
private fun StatusCard(detail: ChangeRequestDetail, assessment: ChangeRequestAssessment, online: Boolean, merge: (MergeMethod) -> Unit) {
    val context = LocalContext.current
    var checksOpen by remember { mutableStateOf(false) }
    var method by remember { mutableStateOf(MergeMethod.Squash) }
    var methodMenu by remember { mutableStateOf(false) }
    val ci = detail.effectiveCI
    val canMerge = detail.lifecycle == ChangeRequestDetail.Lifecycle.Open && assessment.blockers.isEmpty() && online
    Column(Modifier.padding(top = 14.dp).fillMaxWidth().background(Palette.panel, RoundedCornerShape(Metrics.cardRadius))) {
        CardRow(ciIcon(ci.state), ciColor(ci.state), ciTitle(detail, ci), onClick = if (detail.statusCheckRollup.isEmpty()) null else ({ checksOpen = !checksOpen })) {
            if (detail.statusCheckRollup.isNotEmpty()) {
                Icon(Icons.Rounded.KeyboardArrowDown, null, tint = Palette.faint, modifier = Modifier.size(16.dp).rotate(if (checksOpen) 180f else 0f))
            }
        }
        AnimatedVisibility(checksOpen) {
            Column(Modifier.padding(bottom = 6.dp)) {
                for (check in detail.statusCheckRollup) {
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(10.dp),
                        modifier = Modifier.fillMaxWidth().heightIn(min = 36.dp)
                            .clickable { if (check.link.startsWith("https://")) open(context, check.link) }
                            .padding(start = 36.dp, end = 14.dp),
                    ) {
                        val (icon, color) = outcome(check.outcome)
                        Icon(icon, null, tint = color, modifier = Modifier.size(16.dp))
                        Text(check.displayName, style = ui(14f), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                        Text(check.status.lowercase().replace("_", " "), style = ui(12.5f), color = Palette.faint)
                    }
                }
            }
        }
        Divider()
        CardRow(Icons.Rounded.People, Palette.muted, reviewTitle(detail)) {
            Text(reviewDetail(detail), style = ui(13f), color = Palette.faint, maxLines = 1)
        }
        Divider()
        val conflicting = detail.mergeability == ChangeRequestDetail.Mergeability.Conflicting
        CardRow(Icons.AutoMirrored.Rounded.AltRoute, if (conflicting) Palette.danger else Palette.muted, "Branch") {
            Text(
                when (detail.mergeability) {
                    ChangeRequestDetail.Mergeability.Mergeable -> "No conflicts with ${detail.baseRefName}"
                    ChangeRequestDetail.Mergeability.Conflicting -> "Conflicts with ${detail.baseRefName}"
                    ChangeRequestDetail.Mergeability.Unknown -> "Not reported"
                },
                style = ui(13f), color = if (conflicting) Palette.danger else Palette.faint, maxLines = 1,
            )
        }
        val foreground = if (canMerge) Palette.onPlate else Palette.faint
        Row(
            verticalAlignment = Alignment.CenterVertically,
            modifier = Modifier.padding(start = 14.dp, end = 14.dp, top = 12.dp).fillMaxWidth().clip(RoundedCornerShape(12.dp))
                .background(if (canMerge) SolidColor(Palette.plate) else SolidColor(Color.Black.copy(alpha = 0.22f))),
        ) {
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
                verticalAlignment = Alignment.CenterVertically,
                modifier = Modifier.weight(1f).heightIn(min = 44.dp).clickable(enabled = canMerge, role = Role.Button) { merge(method) },
            ) {
                Icon(Icons.AutoMirrored.Rounded.CallMerge, null, tint = foreground, modifier = Modifier.size(18.dp))
                Text(method.label, style = ui(15f, FontWeight.SemiBold), color = foreground)
            }
            Box(Modifier.width(1.dp).height(26.dp).background(Palette.hairline))
            Box {
                Box(
                    Modifier.size(48.dp, 44.dp).clickable(enabled = canMerge, role = Role.Button, onClickLabel = "Merge method") { methodMenu = true },
                    contentAlignment = Alignment.Center,
                ) { Icon(Icons.Rounded.KeyboardArrowDown, "Merge method", tint = foreground) }
                HalterioMenu(methodMenu, { methodMenu = false }) {
                    for (m in MergeMethod.entries) MenuItem(m.label, checked = m == method) { methodMenu = false; method = m }
                }
            }
        }
        val footnote = when (detail.lifecycle) {
            ChangeRequestDetail.Lifecycle.Merged -> "This pull request has been merged."
            ChangeRequestDetail.Lifecycle.Closed -> "This pull request is closed."
            ChangeRequestDetail.Lifecycle.Draft -> "Drafts can’t be merged. Mark it ready for review on GitHub."
            ChangeRequestDetail.Lifecycle.Open -> when {
                !online -> "The computer is offline. Merging runs there, through its agent."
                assessment.blockers.isNotEmpty() -> "Blocked: " + assessment.blockers.joinToString(", ") { it.label } + "."
                else -> "Merging asks the agent to check the PR and run `gh pr merge` on the computer. You review the prompt first."
            }
        }
        Text(MarkdownInline.parse(footnote, 11.5f), style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 14.dp))
    }
}

@Composable
private fun Divider() = Box(Modifier.fillMaxWidth().height(1.dp).background(Palette.hairline))

@Composable
private fun CardRow(icon: ImageVector, iconColor: Color, title: String, onClick: (() -> Unit)? = null, trailing: @Composable RowScope.() -> Unit) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp)
            .then(if (onClick != null) Modifier.clickable(onClick = onClick) else Modifier).padding(horizontal = 14.dp),
    ) {
        Icon(icon, null, tint = iconColor, modifier = Modifier.size(18.dp))
        Text(title, style = ui(15f, FontWeight.Medium), color = Palette.text, modifier = Modifier.weight(1f))
        trailing()
    }
}

private fun ciTitle(detail: ChangeRequestDetail, ci: ChangeRequestCI): String {
    if (ci.totalCount <= 0 || ci.state == CiState.NoChecks) return ci.state.label
    val passed = detail.statusCheckRollup.count { it.outcome == ChangeRequestCheck.Outcome.Passed }
    return when (ci.state) {
        CiState.Passed -> "All checks passed · $passed/${ci.totalCount}"
        CiState.Failed -> "${detail.statusCheckRollup.count { it.outcome == ChangeRequestCheck.Outcome.Failed }} failing · ${ci.totalCount} checks"
        else -> "${ci.state.label} · ${ci.totalCount} checks"
    }
}

private fun reviewTitle(detail: ChangeRequestDetail) = when (detail.decision) {
    ChangeRequestDetail.ReviewDecision.Approved -> "Approved"
    ChangeRequestDetail.ReviewDecision.ChangesRequested -> "Changes requested"
    ChangeRequestDetail.ReviewDecision.ReviewRequired -> "Review required"
    ChangeRequestDetail.ReviewDecision.Unknown -> "Reviews"
}

private fun reviewDetail(detail: ChangeRequestDetail): String {
    val reviewers = detail.reviewers
    reviewers.firstOrNull()?.let { (login, _) -> return if (reviewers.size == 1) login else "$login +${reviewers.size - 1}" }
    if (detail.viewerReviewRequested == true) return "You’re requested"
    return if (detail.reviews.isEmpty()) "None yet" else "${detail.reviews.size} comments"
}

private fun ciIcon(state: CiState) = when (state) {
    CiState.Passed -> Icons.Rounded.CheckCircle
    CiState.Failed -> Icons.Rounded.Cancel
    CiState.Pending -> Icons.Rounded.Schedule
    CiState.Skipped -> Icons.Rounded.SkipNext
    CiState.NoChecks, CiState.Unknown -> Icons.Rounded.Remove
}

private fun ciColor(state: CiState) = when (state) {
    CiState.Passed -> Palette.success
    CiState.Failed -> Palette.danger
    CiState.Pending -> Palette.warning
    else -> Palette.muted
}

private fun outcome(outcome: ChangeRequestCheck.Outcome): Pair<ImageVector, Color> = when (outcome) {
    ChangeRequestCheck.Outcome.Passed -> Icons.Rounded.CheckCircle to Palette.success
    ChangeRequestCheck.Outcome.Failed -> Icons.Rounded.Cancel to Palette.danger
    ChangeRequestCheck.Outcome.Skipped -> Icons.Rounded.SkipNext to Palette.faint
    ChangeRequestCheck.Outcome.Pending -> Icons.Rounded.Schedule to Palette.warning
}

// Activity

@Composable
private fun ActivityList(detail: ChangeRequestDetail, url: String, hostId: String, online: Boolean) {
    val workspace = LocalApp.current.workspace
    val scope = rememberCoroutineScope()
    var draft by rememberSaveable { mutableStateOf("") }
    var posting by remember { mutableStateOf(false) }
    var error by remember { mutableStateOf<String?>(null) }
    val items = detail.activity
    Column(verticalArrangement = Arrangement.spacedBy(12.dp), modifier = Modifier.padding(top = 14.dp)) {
        if (items.isEmpty()) Text("No comments or reviews yet.", style = ui(15f), color = Palette.faint, modifier = Modifier.padding(vertical = 20.dp))
        for (item in items) ActivityRow(item)
        Column(
            verticalArrangement = Arrangement.spacedBy(10.dp),
            modifier = Modifier.padding(top = 6.dp).fillMaxWidth().background(Palette.panel, RoundedCornerShape(Metrics.cardRadius)).padding(14.dp),
        ) {
            ComposerField(draft, { draft = it }, "Leave a comment", minLines = 2, maxLines = 8)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                val message = error
                if (message != null) {
                    Text(message, style = ui(12.5f), color = Palette.danger, maxLines = 2, modifier = Modifier.weight(1f))
                } else {
                    Text("Posted on GitHub as ${detail.viewerLogin ?: "you"}, through the computer.", style = ui(12.5f), color = Palette.faint, modifier = Modifier.weight(1f))
                }
                CapsuleButton(
                    if (posting) "Posting…" else "Comment",
                    {
                        posting = true
                        error = null
                        scope.launch {
                            try {
                                workspace.postComment(draft, url, hostId)
                                draft = ""
                            } catch (failure: Exception) {
                                error = listOfNotNull("Couldn’t post the comment.", failure.message).joinToString(" ")
                            }
                            posting = false
                        }
                    },
                    kind = ButtonKind.Primary, enabled = !posting && online && draft.isNotBlank(),
                )
            }
        }
    }
}

@Composable
private fun ActivityRow(item: ActivityItem) {
    val shape = RoundedCornerShape(14.dp)
    Column(
        verticalArrangement = Arrangement.spacedBy(8.dp),
        modifier = Modifier.fillMaxWidth().background(Palette.panel.copy(alpha = 0.6f), shape).border(1.dp, Palette.hairline, shape).padding(14.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Avatar(item.comment.author, 22.dp)
            Text(item.comment.author, style = ui(14f, FontWeight.SemiBold), color = Palette.text)
            if (item.kind is ActivityItem.Kind.Review) {
                val (label, color) = when (item.comment.state) {
                    "APPROVED" -> "approved" to Palette.success
                    "CHANGES_REQUESTED" -> "requested changes" to Palette.danger
                    else -> "reviewed" to Palette.muted
                }
                Text(label, style = ui(12.5f, FontWeight.Medium), color = color)
            }
            Spacer(Modifier.weight(1f))
            item.comment.date?.let { Text(Formatting.age(it), style = ui(12.5f), color = Palette.faint) }
        }
        val inline = item.kind as? ActivityItem.Kind.Inline
        if (inline != null) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(6.dp)) {
                Icon(Icons.Rounded.Description, null, tint = Palette.muted, modifier = Modifier.size(12.dp))
                Text(
                    (inline.line?.let { "${inline.path}:$it" } ?: inline.path) + if (inline.resolved) " · resolved" else "",
                    style = uiMono(12f), color = Palette.muted, maxLines = 1, overflow = TextOverflow.Ellipsis,
                )
            }
        }
        if (item.comment.body.isNotEmpty()) MarkdownBlocks(item.comment.body, bodySize = 14.5f)
    }
}

// Bottom bar

@Composable
private fun BottomBar(
    modifier: Modifier,
    assessment: ChangeRequestAssessment,
    thread: ThreadSummary?,
    online: Boolean,
    stage: (PullRequestHandoff) -> Unit,
    openThread: () -> Unit,
    showFiles: () -> Unit,
) {
    var menu by remember { mutableStateOf(false) }
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        modifier = modifier.fillMaxWidth()
            .background(Brush.verticalGradient(0f to Palette.canvas.copy(alpha = 0f), 0.5f to Palette.canvas))
            .navigationBarsPadding().padding(start = 20.dp, end = 20.dp, top = 24.dp, bottom = 4.dp),
    ) {
        val handoffs = online && assessment.handoffs.isNotEmpty()
        Box {
            RoundGlassButton(Icons.Rounded.AutoAwesome, "Hand to an agent", enabled = handoffs) { menu = true }
            HalterioMenu(menu, { menu = false }) {
                MenuSection("Hand to an agent")
                for (kind in PullRequestHandoff.entries) {
                    MenuItem(kind.label, handoffIcon(kind), enabled = kind in assessment.handoffs, subtitle = kind.summary) {
                        menu = false
                        stage(kind)
                    }
                }
            }
        }
        Spacer(Modifier.weight(1f))
        if (thread != null) {
            CapsuleButton("Continue session", openThread, kind = ButtonKind.Primary, height = 52.dp)
        } else {
            CapsuleButton(
                "Review in a session", { stage(PullRequestHandoff.Review) }, kind = ButtonKind.Primary, height = 52.dp,
                enabled = online && PullRequestHandoff.Review in assessment.handoffs,
            )
        }
        Spacer(Modifier.weight(1f))
        RoundGlassButton(Icons.Rounded.Description, "Files changed", onClick = showFiles)
    }
}

private fun handoffIcon(kind: PullRequestHandoff) = when (kind) {
    PullRequestHandoff.Review -> Icons.Rounded.Visibility
    PullRequestHandoff.AddressFeedback -> Icons.Rounded.Feedback
    PullRequestHandoff.FixChecks -> Icons.Rounded.WarningAmber
    PullRequestHandoff.ResolveConflicts -> Icons.AutoMirrored.Rounded.CallMerge
}

@Composable
private fun RoundGlassButton(icon: ImageVector, label: String, enabled: Boolean = true, onClick: () -> Unit) {
    Box(
        Modifier.size(52.dp).matteGlass(GlassTint.Panel, CircleShape).clip(CircleShape)
            .clickable(enabled = enabled, role = Role.Button, onClickLabel = label, onClick = onClick),
        contentAlignment = Alignment.Center,
    ) { Icon(icon, label, tint = if (enabled) Palette.text else Palette.faint, modifier = Modifier.size(22.dp)) }
}

// Sheets

/**
 * The prompt is shown, and editable, before anything is sent: pull request
 * text is untrusted, and the person must see everything the agent will read
 * (the desktop stages it in the composer for the same reason).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun HandoffSheet(staged: StagedHandoff, onDismiss: () -> Unit) {
    val app = LocalApp.current
    val workspace = app.workspace
    val state = rememberModalBottomSheetState(skipPartiallyExpanded = true)
    val thread = staged.threadId?.let { workspace.thread(it) }
    val host = workspace.host(staged.hostId)
    // The computer's project for the PR's repository, else the session's, else the first.
    val repoName = staged.detail.repository.substringAfterLast('/')
    val project = host?.projects?.firstOrNull { it.name == repoName } ?: thread?.project ?: host?.projects?.firstOrNull()
    var prompt by remember(staged) { mutableStateOf(staged.prompt) }
    var toThread by remember(staged) { mutableStateOf(thread != null) }
    var model by remember(staged) {
        mutableStateOf(
            workspace.threads.filter { it.hostId == staged.hostId }.maxByOrNull { it.updatedAt }?.model
                ?: ModelChoice(Harness.ClaudeCode, "Opus 5.5", "high"),
        )
    }
    val canSend = host?.link?.isOnline == true && prompt.isNotBlank() && (if (toThread) thread != null else project != null)

    fun send() {
        val id = if (toThread && thread != null) {
            workspace.send(prompt, thread.id)
            thread.id
        } else if (project != null) {
            val id = workspace.createThread(
                staged.hostId, project, staged.detail.baseRefName.ifEmpty { "main" }, true, model, AccessMode.AcceptEdits, prompt,
            )
            workspace.update(id) {
                it.copy(title = "${staged.title}: #${staged.detail.number}", pullRequest = staged.detail.number, pullRequestUrl = staged.detail.url)
            }
            id
        } else {
            return
        }
        onDismiss()
        app.openThread(id)
    }

    ModalBottomSheet(onDismiss, sheetState = state, containerColor = Palette.panel, shape = RoundedCornerShape(topStart = Metrics.sheetRadius, topEnd = Metrics.sheetRadius)) {
        Column(Modifier.fillMaxWidth().navigationBarsPadding().padding(bottom = 8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 6.dp, end = 6.dp, bottom = 14.dp)) {
                androidx.compose.material3.TextButton(onDismiss) { Text("Cancel", style = ui(16f), color = Palette.muted) }
                Spacer(Modifier.weight(1f))
                Text(staged.title, style = ui(17f, FontWeight.SemiBold), color = Palette.text)
                Spacer(Modifier.weight(1f))
                androidx.compose.material3.TextButton(::send, enabled = canSend) {
                    Text("Send", style = ui(16f, FontWeight.SemiBold), color = if (canSend) Palette.text else Palette.faint)
                }
            }
            if (thread != null) {
                MatteSegmented(toThread, listOf(true, false), { if (it) "This session" else "New session" }, Modifier.padding(horizontal = 16.dp)) { toThread = it }
            }
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
                modifier = Modifier.padding(start = 20.dp, end = 20.dp, top = 12.dp),
            ) {
                if (toThread && thread != null) {
                    ProjectChip(thread.project)
                    Text(thread.title, style = ui(14f, FontWeight.Medium), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis)
                } else {
                    if (project != null) {
                        ProjectChip(project)
                        Text(project.name, style = ui(14f, FontWeight.Medium), color = Palette.text)
                    }
                    Text("· ${host?.name ?: ""}", style = ui(14f, FontWeight.Medium), color = Palette.faint)
                    Spacer(Modifier.weight(1f))
                    ModelMenu(model, workspace.catalogFor(staged.hostId), staged.hostId) { model = it }
                }
            }
            val shape = RoundedCornerShape(14.dp)
            Box(
                Modifier.padding(start = 16.dp, end = 16.dp, top = 12.dp).fillMaxWidth().heightIn(min = 200.dp, max = 420.dp)
                    .background(Palette.canvas, shape).border(1.dp, Palette.hairline, shape).padding(10.dp)
                    .verticalScroll(rememberScrollState()),
            ) {
                androidx.compose.foundation.text.BasicTextField(
                    prompt, { prompt = it }, textStyle = uiMono(12.5f).copy(color = Palette.text),
                    cursorBrush = androidx.compose.ui.graphics.SolidColor(Palette.accent), modifier = Modifier.fillMaxWidth(),
                )
            }
            Text(
                "Pull request text is shown as the agent will read it. Edit anything before sending.",
                style = ui(12.5f), color = Palette.faint, modifier = Modifier.padding(horizontal = 20.dp, vertical = 10.dp),
            )
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun FilesSheet(detail: ChangeRequestDetail, onDismiss: () -> Unit) {
    val context = LocalContext.current
    ModalBottomSheet(onDismiss, containerColor = Palette.panel, shape = RoundedCornerShape(topStart = Metrics.sheetRadius, topEnd = Metrics.sheetRadius)) {
        Column(Modifier.navigationBarsPadding()) {
            Row(verticalAlignment = Alignment.CenterVertically, modifier = Modifier.padding(start = 18.dp, end = 18.dp, top = 6.dp, bottom = 12.dp)) {
                Text("Files changed", style = ui(17f, FontWeight.SemiBold), color = Palette.text, modifier = Modifier.weight(1f))
                DiffCounts(detail.additions, detail.deletions, uiMono(13f))
            }
            LazyColumn(Modifier.weight(1f, fill = false).padding(horizontal = 12.dp).clip(RoundedCornerShape(14.dp)).background(Palette.canvas)) {
                items(detail.files, key = { it.path }) { file ->
                    Row(
                        verticalAlignment = Alignment.CenterVertically,
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.fillMaxWidth().heightIn(min = 40.dp).padding(horizontal = 14.dp),
                    ) {
                        Text(file.path, style = uiMono(12.5f), color = Palette.text, maxLines = 1, overflow = TextOverflow.Ellipsis, modifier = Modifier.weight(1f))
                        DiffCounts(file.additions, file.deletions, uiMono(12.5f))
                    }
                    Box(Modifier.padding(start = 14.dp).fillMaxWidth().height(1.dp).background(Palette.hairline))
                }
                if (detail.changedFileCount > detail.files.size) {
                    item {
                        Text("${detail.changedFileCount - detail.files.size} more files on GitHub", style = ui(13f), color = Palette.faint, modifier = Modifier.padding(14.dp))
                    }
                }
            }
            CapsuleButton("Open the diff on GitHub", { SafeLinks.pullRequest(detail.url)?.let { open(context, "$it/files") } }, Modifier.padding(16.dp), height = 46.dp, expand = true)
        }
    }
}

@Composable
fun PullRequestStateBadge(lifecycle: ChangeRequestDetail.Lifecycle) {
    val (title, color) = when (lifecycle) {
        ChangeRequestDetail.Lifecycle.Open -> "Open" to Palette.success
        ChangeRequestDetail.Lifecycle.Draft -> "Draft" to Palette.muted
        ChangeRequestDetail.Lifecycle.Merged -> "Merged" to Palette.merged
        ChangeRequestDetail.Lifecycle.Closed -> "Closed" to Palette.danger
    }
    val icon = when (lifecycle) {
        ChangeRequestDetail.Lifecycle.Merged -> Icons.AutoMirrored.Rounded.CallMerge
        ChangeRequestDetail.Lifecycle.Closed -> Icons.Rounded.Cancel
        else -> Icons.AutoMirrored.Rounded.CallSplit
    }
    Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
        Icon(icon, null, tint = color, modifier = Modifier.size(14.dp))
        Text(title, style = ui(13f, FontWeight.SemiBold), color = color)
    }
}
