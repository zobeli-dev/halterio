package dev.halterio.android.model

import dev.halterio.android.link.LiveMapping
import dev.halterio.android.link.WireEntry
import dev.halterio.android.link.objects
import dev.halterio.android.link.parseJson
import java.time.Instant

/** The same debug demo requests as iOS, decoded just like a connected host's. */
internal fun Workspace.applyRequestFixture(name: String) {
    if (!isDemo) return
    val items = when (name) {
        "plan", "failed" -> """
            {"id":"plan","question":"Review the rollout","options":["Start the rollout","Change the plan"],
             "optionDetails":[{"description":"Verify the release in stages.","preview":"1. Run tests\n2. Release a small batch\n3. Check results"},
                              {"description":"Tell the agent what to revise."}]},
            {"id":"checks","question":"Which checks?","multiSelect":true,"options":["Unit tests","UI tests","Manual checks"]}
        """
        "binary", "offline" -> """{"id":"run","header":"Approve command","question":"Run pnpm test?","options":["Yes","No"]}"""
        "long" -> """{"id":"run","header":"Permission","question":"Run pnpm test --filter checkout --reporter verbose\nthen pnpm test --filter account --reporter verbose\nand save the results to review.txt?","options":["Allow","Deny"]}"""
        "editor" -> """{"id":"text","question":"Review the release note","multiline":true,"prefill":"Release notes\n\nFix login after a session expires."}"""
        else -> return
    }
    val entries = parseJson(
        """
        [{"id":"demo","role":"assistant","status":"complete","parts":[{"kind":"input","id":"ask",
          "requestId":"demo-$name","questions":[$items]}]}]
        """,
    ).objects.mapNotNull(WireEntry::decode)
    val request = LiveMapping.pendingRequest(entries, Harness.ClaudeCode) ?: return
    update("fix-auth") { it.copy(pending = request) }
    if (name == "offline") {
        val id = thread("fix-auth")?.hostId
        hosts = hosts.map { if (it.id == id) it.copy(link = LinkState.Offline(Instant.now().minusSeconds(120))) else it }
    }
}
