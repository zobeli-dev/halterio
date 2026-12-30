import Foundation

/// A session that went on as a new one on another computer (DAN-130). What
/// its screen says (the header's "Continued from Mac mini", the More menu's
/// rows to the other end) is `crates/mobile-link`'s `continuationLines`,
/// shared with Android.
extension Workspace {
    func continuation(_ threadID: String) -> ContinuationLines? {
        // Most sessions have no link, so only the ends of one cross over.
        let links = threads.flatMap { [$0.continuedFrom, $0.continuedTo].compactMap(\.self) }
        guard !links.isEmpty else { return nil }
        let ends = Set(links.map(\.chatId))
        let nodes = threads.filter { $0.continuedFrom != nil || $0.continuedTo != nil || ends.contains($0.id) }.map { thread in
            ContinuationNode(
                id: thread.id,
                title: thread.title,
                computer: placeName(of: thread),
                continuedFrom: thread.continuedFrom,
                continuedTo: thread.continuedTo
            )
        }
        guard nodes.contains(where: { $0.id == threadID }) else { return nil }
        return continuationLines(sessions: nodes).first { $0.id == threadID }
    }
}
