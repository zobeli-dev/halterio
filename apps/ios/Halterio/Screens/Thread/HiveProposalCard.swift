import SwiftUI

/// A bug's proposal of another bug in its transcript (docs/design/hive.md
/// §7): the face, the name, what it would be for and where it would work.
/// The phone doesn't make bugs, so instead of the desktop's "Review and
/// create…" it says where to make it. Everything on it is agent text the
/// host clipped: shown as text, never as a link.
struct HiveProposalCard: View {
    var proposal: HiveProposal
    var sessionID: String

    @Environment(Workspace.self) private var workspace

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text(hiveProposalTitle(proposer: workspace.hiveProposer(sessionID)))
                .font(.ui(12.5, .medium))
                .foregroundStyle(Palette.muted)
            HStack(alignment: .top, spacing: 12) {
                HiveFaceView(species: proposal.species ?? "ant", side: 40)
                VStack(alignment: .leading, spacing: 3) {
                    Text(proposal.name).font(.ui(16, .semibold)).foregroundStyle(Palette.text)
                    if let purpose = proposal.purpose, !purpose.isEmpty {
                        Text(purpose).font(.ui(14)).foregroundStyle(Palette.muted)
                    }
                    Text(workspace.hiveProposalPlaces(proposal)).font(.ui(13)).foregroundStyle(Palette.faint)
                }
            }
            Text(hiveProposalHint()).font(.ui(13)).foregroundStyle(Palette.faint)
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Palette.panel, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous).strokeBorder(Palette.edge))
        .textSelection(.enabled)
        .accessibilityElement(children: .combine)
    }
}

extension Workspace {
    /// The bug that proposes from `sessionID`: the session's own name, or
    /// its bug's when it is one of a bug's other conversations (H13).
    func hiveProposer(_ sessionID: String) -> String? {
        let bugID = hiveRows.first { $0.threadIds.contains(sessionID) }?.id ?? sessionID
        return hiveRow(bugID)?.name ?? thread(bugID)?.title
    }

    /// "Works in api and web-app": the projects this phone knows by name,
    /// then how many it doesn't, then the repositories.
    func hiveProposalPlaces(_ proposal: HiveProposal) -> String {
        let projects = hosts.flatMap(\.projects)
        let known = proposal.spaceIDs.compactMap { id in projects.first { $0.id == id }?.name }
        return hiveProposalWorksIn(
            known: known, unknown: UInt32(proposal.spaceIDs.count - known.count), githubRepos: proposal.githubRepos
        )
    }
}
