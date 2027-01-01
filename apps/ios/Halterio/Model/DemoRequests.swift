#if DEBUG
import Foundation

/// -screen thread -requestFixture plan | failed | binary | long | offline | editor
/// Exercise the same question decoder and option mapping as a connected host.
extension Workspace {
    func applyRequestFixture(_ name: String) {
        guard isDemo, let index = index(of: "fix-auth") else { return }
        let items: String
        switch name {
        case "plan", "failed":
            items = #"""
            {"id":"plan","question":"Review the rollout","options":["Start the rollout","Change the plan"],
             "optionDetails":[{"description":"Verify the release in stages.","preview":"1. Run tests\n2. Release a small batch\n3. Check results"},
                              {"description":"Tell the agent what to revise."}]},
            {"id":"checks","question":"Which checks?","multiSelect":true,"options":["Unit tests","UI tests","Manual checks"]}
            """#
        case "binary", "offline":
            items = #"{"id":"run","header":"Approve command","question":"Run pnpm test?","options":["Yes","No"]}"#
        case "long":
            items = #"{"id":"run","header":"Permission","question":"Run pnpm test --filter checkout --reporter verbose\nthen pnpm test --filter account --reporter verbose\nand save the results to review.txt?","options":["Allow","Deny"]}"#
        case "editor":
            items = #"{"id":"text","question":"Review the release note","multiline":true,"prefill":"Release notes\n\nFix login after a session expires."}"#
        default: return
        }
        let json = """
        [{"id":"demo","role":"assistant","status":"complete","parts":[{"kind":"input","id":"ask",
          "requestId":"demo-\(name)","questions":[\(items)]}]}]
        """
        guard let entries = try? Wire.decode([WireEntry].self, json),
              let request = LiveMapping.pendingRequest(entries, harness: .claudeCode) else { return }
        threads[index].pending = request
        if name == "offline", let host = hosts.firstIndex(where: { $0.id == threads[index].hostID }) {
            hosts[host].link = .offline(lastSeen: Date().addingTimeInterval(-120))
        }
    }
}
#endif
